//! Ahmed's approved home screen, ported from `AClient-desktop/ui/index.html`.
//!
//! The mockup is a fixed 1440x900 composition of absolutely positioned elements.
//! Everything here is expressed in that same design space and scaled uniformly to
//! the window, so at 1440x900 the result is 1:1 with the mockup.
//!
//! The decorative layer (background art, the green glow, the rotating mark and the
//! character sprite) is painted with Skia inside one render callback, so the intro
//! timeline runs without rebuilding the element tree. Text, chips and the mods list
//! are ordinary Freya elements so they use the real font and the real instance data.

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use bytes::Bytes;
use freya::engine::prelude::{Paint, SamplingOptions, SkData, SkImage, SkRect};
use freya::prelude::*;
use freya::router::RouterContext;
use oneclient_common::domain::GameLoader;
use oneclient_content::packages::ContentType;
use skia_safe::canvas::SrcRectConstraint;
#[allow(deprecated)]
use skia_safe::gradient_shader;
use skia_safe::sampling_options::FilterMode;
use skia_safe::{ClipOp, Color as SkColor, PaintCap, PaintJoin, PaintStyle, PathBuilder, TileMode};

use crate::AppAssets;
use crate::components::{HomeStack, Icon, IconType, use_microsoft_login};
use crate::hooks::{
    cluster_content_items, settled_or_loading, use_active_cluster_id, use_cluster_content,
    use_clusters, use_dispatch, use_game_snapshot, use_launcher, use_settings_snapshot,
};
use crate::i18n::t;
use crate::sound::{self, Cue};
use crate::theme::font;
use crate::utils::sort_clusters_for_home;
use crate::view::app::{folder_in_use, launch_button_state, launch_syncing};

// ---------------------------------------------------------------- design space

const DW: f32 = 1440.;
const DH: f32 = 900.;

const GREEN: (u8, u8, u8) = (201, 242, 75);

// Intro timeline in seconds, exactly as in the mockup's script.
const FADE1: f32 = 0.32;
const SPIN1: f32 = 1.70;
const FLY1: f32 = 2.55;
const TXT0: f32 = 2.35;
const TXT1: f32 = 2.95;
const CHAR0: f32 = 2.55;

// Mark geometry (viewBox units, -187..187)
const CX: f32 = 720.;
const CY: f32 = 450.;
const HX: f32 = 80.;
const HY: f32 = 66.;
const RB: f32 = 110.;
const PAD: f32 = 187.;
const HEAD_R: f32 = 40.;
const TWO: f32 = std::f32::consts::TAU;

/// The design's installed-mod rows, for screenshots only (see ACLINTE_HOME_DEMO).
const DEMO_MODS: [(&str, &str); 8] = [
    ("Sodium", "0.5.11"),
    ("Iris Shaders", "1.7.3"),
    ("Lithium", "0.13.1"),
    ("Cloth Config", "15.0.2"),
    ("Fabric API", "0.92.2"),
    ("FerriteCore", "6.0.1"),
    ("Indium", "1.0.34"),
    ("Krypton", "0.2.3"),
];

// The approved character is the hooded figure with the white eyes and the lime rim,
// cut from the design. It is one image, so it walks in by sliding in from the right
// edge with a small step bob and settling into this exact rect of the design space.
const CHAR_LEFT: f32 = 1138.;
const CHAR_TOP: f32 = 182.;
const CHAR_W: f32 = 210.;
const CHAR_H: f32 = 680.;
/// how far right of its place the figure starts, in design pixels: far enough that it
/// begins behind the frame's edge and walks in
const CHAR_SLIDE: f32 = 320.;
/// how long the walk-in takes, in seconds
const CHAR_WALK: f32 = 1.25;
/// The idle life fades in over this many seconds once the walk-in has settled, so it
/// never pops on.
const IDLE_IN: f32 = 0.6;
/// One breath takes this long, in seconds.
const BREATH_S: f32 = 3.6;
/// The sprite's two eyes, in its own pixels: left, top, right, bottom.
const CHAR_EYES: [(f32, f32, f32, f32); 2] = [(71., 129., 80., 151.), (98., 109., 107., 132.)];
/// The colour of the face the eyes sit on, sampled from the sprite itself.
const FACE: (u8, u8, u8) = (57, 61, 73);

// the mark's own box in the approved design, centred on (HX, HY)
const LOGO_W: f32 = 84.;

fn clamp01(v: f32) -> f32 {
    v.clamp(0., 1.)
}
fn eo(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}
fn ei(t: f32) -> f32 {
    t * t
}
fn eio(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

/// Whether the figure is alive. `ACLINTE_IDLE=0` holds it at the design's own pose,
/// which is what the still that measures the design against the mockup needs: the
/// breathing and the lean are motion, and a still caught mid-breath is not the design.
fn idle_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("ACLINTE_IDLE")
            .map(|v| v.trim() != "0")
            .unwrap_or(true)
    })
}

/// Walks a table of holds, easing from one value to the next over `turn` seconds and
/// then holding still. Uneven holds are the point: nothing lands on a beat.
fn idle_steps(it: f32, steps: &[(f32, f32)], turn: f32) -> f32 {
    let total: f32 = steps.iter().map(|step| step.0).sum();
    let mut u = it.rem_euclid(total);
    let mut prev = 0.;
    for (hold, value) in steps {
        let (hold, value) = (*hold, *value);
        if u < hold {
            return prev + (value - prev) * eio(clamp01(u / turn));
        }
        u -= hold;
        prev = value;
    }
    prev
}

/// The body's lean at `it` seconds after it settled, in degrees. The figure is one
/// flattened image, so the lean takes the whole body with it; the head has its own
/// turn on top of this.
fn idle_sway(it: f32) -> f32 {
    // (hold in seconds, lean in degrees); the sum is the period, about a minute
    const STEPS: [(f32, f32); 12] = [
        (1.2, 0.0),
        (3.1, 0.5),
        (5.2, 0.42),
        (2.7, -0.3),
        (6.1, -0.55),
        (3.4, -0.2),
        (4.1, 0.35),
        (5.8, 0.12),
        (2.9, -0.45),
        (4.4, 0.0),
        (6.6, 0.25),
        (3.6, -0.12),
    ];
    idle_steps(it, &STEPS, 1.4)
}

/// The head's own turn, on a different clock from the body's lean so the two never
/// move together: it looks one way, holds, comes back.
fn idle_head(it: f32) -> f32 {
    const STEPS: [(f32, f32); 10] = [
        (0.8, 0.0),
        (2.4, 3.5),
        (4.8, 3.0),
        (2.1, -2.6),
        (5.4, -3.4),
        (3.0, -1.0),
        (2.6, 2.2),
        (4.4, 0.4),
        (3.8, -2.0),
        (4.0, 0.0),
    ];
    idle_steps(it, &STEPS, 1.1)
}

/// A blink every few seconds, on two uneven clocks so it never lands on a beat. The
/// window is about two frames at 30 fps.
fn idle_blink(it: f32) -> bool {
    (it / 1.9).fract() < 0.032 || (it / 2.7 + 0.55).fract() < 0.028
}

/// Frames this window actually painted, for the capture diagnostics.
static PAINTS: AtomicU64 = AtomicU64::new(0);
/// Microseconds spent inside the paint callback, same reason.
static PAINT_US: AtomicU64 = AtomicU64::new(0);

struct MarkPose {
    r: f32,
    x: f32,
    y: f32,
    angle_a: f32,
    angle_b: f32,
    alpha: f32,
}

/// The mark's pose at `t`, mirroring the mockup's `state()`.
fn mark_pose(t: f32) -> MarkPose {
    let counter = |t: f32| {
        let u = clamp01((t - FADE1) / (SPIN1 - FADE1));
        let e = eio(u);
        (TWO * (52. / 360.) * e, -TWO * (38. / 360.) * e)
    };
    let (sa, sb) = counter(t);
    if t < FADE1 {
        let k = t / FADE1;
        MarkPose {
            r: RB * (0.52 + 0.48 * eo(k)),
            x: CX,
            y: CY,
            angle_a: sa,
            angle_b: sb,
            alpha: k,
        }
    } else if t < SPIN1 {
        let u = (t - FADE1) / (SPIN1 - FADE1);
        MarkPose {
            r: RB * (1. + 0.012 * (std::f32::consts::PI * u).sin()),
            x: CX,
            y: CY,
            angle_a: sa,
            angle_b: sb,
            alpha: 1.,
        }
    } else if t < FLY1 {
        let u = (t - SPIN1) / (FLY1 - SPIN1);
        let e = eio(u);
        let w = TWO * 2. * ei(u);
        let p = eio(u).powf(1.35);
        let s = 1. + 0.06 * (std::f32::consts::PI * (1.0f32).min(u * 2.2)).sin()
            - 0.79 * u.powf(2.1);
        MarkPose {
            r: RB * s,
            x: CX + (HX - CX) * p,
            y: CY + (HY - CY) * p,
            angle_a: sa * (1. - e) + w,
            angle_b: sb * (1. - e) + w,
            alpha: 1.,
        }
    } else {
        let d = t - FLY1;
        let spin = TWO * 2. + TWO * 0.022 * d;
        MarkPose {
            r: HEAD_R,
            x: HX,
            y: HY,
            angle_a: spin,
            angle_b: spin,
            alpha: 1.,
        }
    }
}

/// How visible the background art and the home content are at time `t`.
fn fades(t: f32) -> (f32, f32) {
    let fb = if t < FADE1 {
        0.
    } else {
        eio(clamp01((t - 1.05) / 0.75))
    };
    let ft = eio(clamp01((t - TXT0) / (TXT1 - TXT0)));
    (fb, ft)
}

// ---------------------------------------------------------------- image cache

#[derive(Default)]
struct Images {
    bg: Option<SkImage>,
    char_img: RefCell<Option<SkImage>>,
}

fn decode_image(bytes: &Bytes) -> Option<SkImage> {
    let data = unsafe { SkData::new_bytes(bytes) };
    let image = SkImage::from_encoded(data)?;
    Some(image.make_raster_image(None, None).unwrap_or(image))
}

impl Images {
    fn background(&mut self) -> Option<&SkImage> {
        if self.bg.is_none() {
            self.bg = AppAssets::get_bytes("aclinte/bg.png")
                .as_ref()
                .and_then(decode_image);
        }
        self.bg.as_ref()
    }

    /// The approved hooded character, decoded once and kept.
    fn character(&self) -> Option<SkImage> {
        let mut cache = self.char_img.borrow_mut();
        if cache.is_none() {
            *cache = AppAssets::get_bytes("aclinte/char.png")
                .as_ref()
                .and_then(decode_image);
        }
        cache.clone()
    }

}

// ---------------------------------------------------------------- component

#[derive(PartialEq)]
pub struct AClinteHome;

impl Component for AClinteHome {
    fn render(&self) -> impl IntoElement {
        // the settings' switch and level reach every cue through one pair of atomics
        let settings = use_settings_snapshot().settings;
        sound::set_level(settings.sound_enabled, settings.sound_volume);

        let mut viewport = use_state(|| (0f32, 0f32));
        let mut text_alpha = use_state(|| 0f32);
        let clock = use_hook(|| Rc::new(Cell::new(0f32)));
        let images = use_hook(|| Rc::new(RefCell::new(Images::default())));
        // The intro starts when the window first paints, not when the component mounts: the
        // window takes a moment to appear, and the mark has to be seen spinning from its
        // first visible frame.
        let start = use_hook(|| Rc::new(Cell::new(None::<Instant>)));
        // the settle cue fires once, when the figure has finished walking in
        let settled = use_hook(|| Rc::new(Cell::new(false)));

        // One frame loop for the intro and the idle spin. It writes a plain Cell that
        // the Skia layer reads, and only touches reactive state while the text is
        // still fading in, so the element tree is not rebuilt every frame.
        use_hook({
            let clock = clock.clone();
            let start = start.clone();
            let settled = settled.clone();
            move || {
                spawn(async move {
                    let ticker = RenderingTicker::get();
                    let window = Platform::get().current_window();
                    // A capture can drive its own cadence. On a headless runner the compositor's
                    // frame callback arrives a few times a second, which turns the intro into a
                    // slideshow; ACLINTE_FRAME_HZ paces the loop with a timer instead. Nothing
                    // changes unless it is set.
                    let hz = std::env::var("ACLINTE_FRAME_HZ")
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|hz| (10..=240).contains(hz));
                    // ACLINTE_FRAME_LOG=<file> writes how many times the loop ticked and how
                    // many frames the window actually painted, once a second. Diagnostics only.
                    let log_path = std::env::var("ACLINTE_FRAME_LOG").ok();
                    // ACLINTE_STEP_FILE=<file> freezes the intro on a fixed timestep: the file
                    // holds the time in seconds, the loop paints that time and never advances on
                    // its own. A capture then grabs frame N at exactly t = N/30 instead of
                    // sampling a window that only presents a dozen times a second.
                    let step_path = std::env::var("ACLINTE_STEP_FILE").ok();
                    let mut last_report = Instant::now();
                    let mut ticks = 0u64;
                    let mut sleep_us = 0u64;
                    let mut redraw_us = 0u64;
                    loop {
                        let sleep_start = Instant::now();
                        if step_path.is_some() {
                            tokio::time::sleep(std::time::Duration::from_millis(6)).await;
                        } else {
                            match hz {
                                Some(hz) => {
                                    tokio::time::sleep(std::time::Duration::from_millis(1000 / hz))
                                        .await
                                }
                                None => ticker.tick().await,
                            }
                        }
                        sleep_us += sleep_start.elapsed().as_micros() as u64;
                        let t = match step_path.as_ref() {
                            Some(path) => std::fs::read_to_string(path)
                                .ok()
                                .and_then(|v| v.trim().parse::<f32>().ok())
                                .unwrap_or(0.),
                            None => start
                                .get()
                                .map(|s| s.elapsed().as_secs_f32())
                                .unwrap_or(0.),
                        };
                        ticks += 1;
                        if let Some(path) = log_path.as_ref()
                            && last_report.elapsed().as_secs_f32() >= 1.
                        {
                            let paints = PAINTS.swap(0, Ordering::Relaxed);
                            let paint_us = PAINT_US.swap(0, Ordering::Relaxed);
                            if let Ok(mut file) = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(path)
                            {
                                let avg_ms = if paints > 0 { paint_us as f64 / paints as f64 / 1000. } else { 0. };
                                let per_sleep = if ticks > 0 { sleep_us as f64 / ticks as f64 / 1000. } else { 0. };
                                let per_redraw = if ticks > 0 { redraw_us as f64 / ticks as f64 / 1000. } else { 0. };
                                let _ = writeln!(
                                    file,
                                    "{:.1}s ticks={ticks} paints={paints} paint_ms={avg_ms:.1} sleep_ms={per_sleep:.1} redraw_ms={per_redraw:.1}",
                                    t
                                );
                            }
                            ticks = 0;
                            sleep_us = 0;
                            redraw_us = 0;
                            last_report = Instant::now();
                        }
                        clock.set(t);
                        sound::set_now(t);
                        if t >= CHAR0 + CHAR_WALK && !settled.get() {
                            settled.set(true);
                            sound::play(Cue::Settle);
                        }
                        let (_, ft) = fades(t);
                        if (*text_alpha.peek() - ft).abs() > 0.01 {
                            text_alpha.set(ft);
                        }
                        let redraw_start = Instant::now();
                        window.request_redraw();
                        redraw_us += redraw_start.elapsed().as_micros() as u64;
                    }
                });
            }
        });

        // ---- real launcher state ----
        let clusters_query = use_clusters();
        let mut active_id = use_active_cluster_id();
        let dispatch = use_dispatch();
        let game = use_game_snapshot();
        let launcher = use_launcher();

        let clusters = settled_or_loading(&clusters_query).unwrap_or_default();
        let sorted = sort_clusters_for_home(clusters);
        if active_id.read().is_none()
            && let Some(first) = sorted.first()
        {
            *active_id.write() = Some(first.id);
        }
        let active = active_id
            .read()
            .and_then(|id| sorted.iter().find(|c| c.id == id).cloned())
            .or_else(|| sorted.first().cloned());

        let cluster_id = active.as_ref().map(|c| c.id).unwrap_or(-1);
        let content = use_cluster_content(cluster_id, ContentType::Mod);
        let mods = cluster_content_items(&content);
        // Screenshot support: with ACLINTE_HOME_DEMO set, an empty install shows the
        // design's rows so a capture is representative. Nothing changes without it.
        let demo = mods.is_empty() && std::env::var_os("ACLINTE_HOME_DEMO").is_some();
        let rows: Vec<(String, String)> = if demo {
            DEMO_MODS.iter().map(|(n, v)| ((*n).to_string(), (*v).to_string())).collect()
        } else {
            mods.iter()
                .map(|item| {
                    let name = item
                        .display_name
                        .clone()
                        .unwrap_or_else(|| item.file_name.trim_end_matches(".jar").to_string());
                    (name, item.display_version.clone().unwrap_or_default())
                })
                .collect()
        };
        let mod_count = rows.len();

        let mc_version = active
            .as_ref()
            .map(|c| c.mc_version.clone())
            .unwrap_or_default();

        // Both chips are real menus: the first picks which instance (and so which
        // Minecraft version) PLAY launches, the second sets the loader build.
        let mut version_menu = use_state(|| false);

        let syncing = active
            .as_ref()
            .map(|c| launch_syncing(&launcher, c.uses_bundles()))
            .unwrap_or(false);
        let (shared_dir_taken, _tooltip) = folder_in_use(&game, &sorted, cluster_id);
        let play_enabled = if active.is_some() {
            launch_button_state(&game, cluster_id, syncing, shared_dir_taken).1
        } else {
            false
        };

        let (vw, vh) = *viewport.read();
        let s = if vw > 0. && vh > 0. {
            (vw / DW).min(vh / DH)
        } else {
            1.
        };
        let ox = (vw - DW * s) * 0.5;
        let oy = (vh - DH * s) * 0.5;
        let ft = *text_alpha.read();

        let decor = {
            let clock = clock.clone();
            let images = images.clone();
            let start = start.clone();
            let render_cb = RenderCallback::new(move |ctx: &mut FillRenderContext| {
                let RenderTarget::Background { canvas, .. } = &ctx.target else {
                    return;
                };
                if start.get().is_none() {
                    start.set(Some(Instant::now()));
                    sound::play(Cue::Intro);
                }
                let paint_start = Instant::now();
                PAINTS.fetch_add(1, Ordering::Relaxed);
                let t = clock.get();
                let (fb, ft) = fades(t);
                let mut images = images.borrow_mut();
                paint_decor(canvas, &mut images, t, fb, ft, s, ox, oy, vw, vh);
                PAINT_US.fetch_add(paint_start.elapsed().as_micros() as u64, Ordering::Relaxed);
            });
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .position(Position::new_absolute())
                .layer(Layer::Relative(0))
                .interactive(false)
                .background(render_cb)
        };

        let mut stage = rect()
            .width(Size::fill())
            .height(Size::fill())
            .position(Position::new_absolute())
            .layer(Layer::Relative(1));

        // ---- header ----
        stage = stage
            .child(text_at(
                ox + 127. * s,
                oy + 60.5 * s,
                17.5,
                500.,
                0.4,
                (233, 233, 240),
                "AClient",
                s,
                ft,
                120.,
            ))
            .child(text_at(
                ox + 127. * s,
                oy + 81.5 * s,
                11.5,
                300.,
                0.9,
                (112, 112, 126),
                &subtitle(&mc_version),
                s,
                ft,
                200.,
            ));

        // ---- versions / create / mods nav ----
        let mut open = consume_context::<HomeStack>().open;
        let mut show_create = use_state(|| false);
        stage = stage
            .child(
                rect()
                    .width(Size::px(96. * s))
                    .height(Size::px(26. * s))
                    .position(Position::new_absolute().top(oy + 45. * s).left(ox + 493. * s))
                    .center()
                    .on_press(move |_| open.set(true))
                    .child(plain(15., 500., 1.6, (236, 236, 242), t("oneclient.home.tab.versions"), s)),
            )
            .child(
                rect()
                    .width(Size::px(188. * s))
                    .height(Size::px(26. * s))
                    .position(Position::new_absolute().top(oy + 45. * s).left(ox + 609. * s))
                    .center()
                    .on_press(move |_| show_create.set(true))
                    .child(plain(15., 500., 1.6, (150, 150, 160), t("oneclient.home.tab.create"), s)),
            )
            .child(
                rect()
                    .width(Size::px(120. * s))
                    .height(Size::px(26. * s))
                    .position(Position::new_absolute().top(oy + 45. * s).left(ox + 823. * s))
                    .center()
                    .on_press(move |_| {
                        let _ = RouterContext::get().push(crate::Route::Browser {
                            cluster_id,
                            package_type: "mod".to_string(),
                            pick_cluster: false,
                        });
                    })
                    .child(plain(15., 500., 1.6, (150, 150, 160), t("oneclient.home.tab.mod_library"), s)),
            )
            .child(
                rect()
                    .width(Size::px(75. * s))
                    .height(Size::px(2. * s))
                    .position(Position::new_absolute().top(oy + 75. * s).left(ox + 501. * s))
                    .background(Color::from_rgb(GREEN.0, GREEN.1, GREEN.2)),
            );

        if *show_create.read() {
            stage = stage.child(crate::view::app::clusters::CreateInstanceModal::new(move |()| {
                show_create.set(false)
            }));
        }

        // ---- window buttons: the design's four boxes, and they work ----
        let minimize = |_| {
            Platform::get().with_window(Platform::window_id(), |win| {
                win.set_minimized(true);
            });
        };
        let maximize = |_| {
            Platform::get().with_window(Platform::window_id(), |win| {
                win.set_maximized(true);
            });
        };
        let restore = |_| {
            Platform::get().with_window(Platform::window_id(), |win| {
                win.set_maximized(false);
            });
        };
        let close = |_| crate::platform::close();
        let window_button = |left: f32, icon: IconType| {
            rect()
                .width(Size::px(31. * s))
                .height(Size::px(27. * s))
                .position(Position::new_absolute().top(oy + 7. * s).left(ox + left * s))
                .center()
                .corner_radius(CornerRadius::new_all(8. * s))
                .background(Color::from_argb(6, 255, 255, 255))
                .border(
                    Border::new()
                        .fill(Color::from_argb(28, 255, 255, 255))
                        .width(1. * s),
                )
                .child(Icon::new(icon).size(13. * s).color(Color::from_rgb(146, 148, 160)))
        };
        stage = stage
            .child(window_button(1261., IconType::Minus).on_press(minimize))
            .child(window_button(1299., IconType::Square).on_press(maximize))
            .child(window_button(1337., IconType::Maximize01).on_press(restore))
            .child(window_button(1375., IconType::X).on_press(close));

        // ---- PLAY ----
        // hover and pressed, because the button has to answer the pointer: the ring
        // brightens and takes a lime wash under it, and fills while it is held
        let mut play_hover = use_state(|| false);
        let mut play_down = use_state(|| false);
        let play_dispatch = dispatch.clone();
        stage = stage.child(
            rect()
                .width(Size::px(286. * s))
                .height(Size::px(88. * s))
                .position(Position::new_absolute().top(oy + 299. * s).left(ox + 577. * s))
                .center()
                .corner_radius(CornerRadius::new_all(44. * s))
                .background(if *play_down.read() {
                    Color::from_argb(46, GREEN.0, GREEN.1, GREEN.2)
                } else if *play_hover.read() {
                    Color::from_argb(20, GREEN.0, GREEN.1, GREEN.2)
                } else {
                    Color::from_argb(0, 0, 0, 0)
                })
                .border(
                    Border::new()
                        .fill(Color::from_argb(
                            if *play_hover.read() { 255 } else { 225 },
                            GREEN.0,
                            GREEN.1,
                            GREEN.2,
                        ))
                        .width(2. * s),
                )
                .opacity(if play_enabled { 1. } else { 0.45 })
                .on_pointer_over(move |_| play_hover.set(true))
                .on_pointer_out(move |_| {
                    play_hover.set(false);
                    play_down.set(false);
                })
                .on_pointer_down(move |_| play_down.set(true))
                .on_global_pointer_up(move |_| play_down.set(false))
                .on_press(move |_| {
                    sound::play(Cue::Play);
                    if play_enabled && cluster_id >= 0 {
                        play_dispatch.launch_cluster(cluster_id);
                    }
                })
                .child(plain(21., 500., 7., GREEN, t("oneclient.home.play"), s)),
        );

        // ---- profile card: the instance PLAY launches ----
        let profile_name = active
            .as_ref()
            .map(|c| c.default_name())
            .unwrap_or_else(|| "-".to_string());
        stage = stage
            .child(
                rect()
                    .width(Size::px(300. * s))
                    .height(Size::px(56. * s))
                    .position(Position::new_absolute().top(oy + 405. * s).left(ox + 570. * s))
                    .corner_radius(CornerRadius::new_all(10. * s))
                    .background(Color::from_argb(18, 255, 255, 255))
                    .border(
                        Border::new()
                            .fill(Color::from_argb(45, 255, 255, 255))
                            .width(1. * s),
                    ),
            )
            .child(
                rect()
                    .width(Size::px(1. * s))
                    .height(Size::px(30. * s))
                    .position(Position::new_absolute().top(oy + 418. * s).left(ox + 767. * s))
                    .background(Color::from_argb(30, 255, 255, 255)),
            )
            .child(text_at(
                ox + 596. * s,
                oy + 433. * s,
                20.,
                500.,
                0.2,
                (233, 233, 236),
                &profile_name,
                s,
                ft,
                150.,
            ))
            .child(
                rect()
                    .width(Size::px(70. * s))
                    .height(Size::px(56. * s))
                    .position(Position::new_absolute().top(oy + 405. * s).left(ox + 775. * s))
                    .center()
                    .on_press(move |_| {
                        let next = !*version_menu.peek();
                        version_menu.set(next);
                    })
                    .child(plain(12., 500., 2.2, GREEN, t("oneclient.home.use"), s)),
            );

        if *version_menu.read() {
            let rows: Vec<Element> = sorted
                .iter()
                .take(9)
                .map(|c| {
                    let id = c.id;
                    let picked = id == cluster_id;
                    menu_row(
                        c.default_name(),
                        c.mc_version.clone(),
                        picked,
                        s,
                        move |_| {
                            *active_id.write() = Some(id);
                            version_menu.set(false);
                        },
                    )
                })
                .collect();
            stage = stage
                .child(menu_backdrop(version_menu))
                .child(menu_panel(ox + 570. * s, oy + 465. * s, 300. * s, s, rows));
        }

        // ---- mods ----
        stage = stage
            .child(text_at(
                ox + 472. * s,
                oy + 486. * s,
                12.,
                500.,
                2.,
                (92, 92, 104),
                t("oneclient.home.installed_mods"),
                s,
                ft,
                240.,
            ))
            .child(text_at(
                ox + 951. * s,
                oy + 486. * s,
                12.,
                500.,
                2.,
                (64, 64, 74),
                &if crate::i18n::rtl() {
                    format!("{} {mod_count}", t("oneclient.home.total"))
                } else {
                    format!("{mod_count} {}", t("oneclient.home.total"))
                },
                s,
                ft,
                140.,
            ))
            .child(mod_list(ox, oy, s, &rows))
            // the design fades the list's last row instead of cutting it
            .child(
                rect()
                    .width(Size::px(500. * s))
                    .height(Size::px(58. * s))
                    .position(Position::new_absolute().top(oy + 680. * s).left(ox + 470. * s))
                    .interactive(false)
                    .background(
                        LinearGradient::new()
                            .stop((Color::from_argb(0, 11, 11, 15), 0.0))
                            .stop((Color::from_argb(255, 11, 11, 15), 1.0))
                            .angle(0.),
                    ),
            );

        // ---- login ----
        let ms_login = use_microsoft_login();
        stage = stage
            .child(text_at(
                ox + 472. * s,
                oy + 758. * s,
                12.,
                500.,
                2.,
                (92, 92, 104),
                t("oneclient.home.login"),
                s,
                ft,
                120.,
            ))
            .child(
                rect()
                    .width(Size::px(239. * s))
                    .height(Size::px(53. * s))
                    .position(Position::new_absolute().top(oy + 771. * s).left(ox + 471. * s))
                    .corner_radius(CornerRadius::new_all(10. * s))
                    .background(Color::from_argb(8, 255, 255, 255))
                    .border(
                        Border::new()
                            .fill(Color::from_argb(30, 255, 255, 255))
                            .width(1. * s),
                    )
                    .on_press(move |_| {
                        let _ = RouterContext::get().push(crate::Route::SettingsAccounts {});
                    }),
            )
            .child(
                rect()
                    .width(Size::px(7. * s))
                    .height(Size::px(7. * s))
                    .position(Position::new_absolute().top(oy + 792. * s).left(ox + 493. * s))
                    .corner_radius(CornerRadius::new_all(3.5 * s))
                    .border(
                        Border::new()
                            .fill(Color::from_argb(210, 200, 200, 210))
                            .width(1.4 * s),
                    ),
            )
            .child(
                rect()
                    .width(Size::px(13. * s))
                    .height(Size::px(6. * s))
                    .position(Position::new_absolute().top(oy + 800. * s).left(ox + 491. * s))
                    .corner_radius(CornerRadius::new_all(3. * s))
                    .border(
                        Border::new()
                            .fill(Color::from_argb(210, 200, 200, 210))
                            .width(1.4 * s),
                    ),
            )
            .child(text_at(
                ox + 519. * s,
                oy + 799. * s,
                13.,
                500.,
                0.2,
                (222, 222, 228),
                t("oneclient.home.offline_login"),
                s,
                ft,
                160.,
            ))
            .child(
                rect()
                    .width(Size::px(239. * s))
                    .height(Size::px(53. * s))
                    .position(Position::new_absolute().top(oy + 771. * s).left(ox + 730. * s))
                    .corner_radius(CornerRadius::new_all(10. * s))
                    .background(Color::from_argb(8, 255, 255, 255))
                    .border(
                        Border::new()
                            .fill(Color::from_argb(110, 96, 140, 220))
                            .width(1. * s),
                    )
                    .on_press(move |_| ms_login.start()),
            )
            .child(ms_square(ox + 749. * s, oy + 790. * s, s, (242, 80, 34)))
            .child(ms_square(ox + 757. * s, oy + 790. * s, s, (127, 186, 0)))
            .child(ms_square(ox + 749. * s, oy + 799. * s, s, (0, 164, 239)))
            .child(ms_square(ox + 757. * s, oy + 799. * s, s, (255, 185, 0)))
            .child(text_at(
                ox + 778. * s,
                oy + 798. * s,
                15.,
                500.,
                0.2,
                (222, 222, 228),
                t("oneclient.home.microsoft_login"),
                s,
                ft,
                170.,
            ));

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(Color::from_rgb(5, 5, 7))
            .overflow(Overflow::Clip)
            .on_sized(move |e: Event<SizedEventData>| {
                let area = e.data().area;
                let next = (area.width(), area.height());
                if *viewport.peek() != next {
                    viewport.set(next);
                }
            })
            .child(decor)
            .child(stage.opacity(ft))
    }
}

fn loader_name(loader: GameLoader) -> String {
    match loader {
        GameLoader::Vanilla => "Vanilla",
        GameLoader::Forge => "Forge",
        GameLoader::NeoForge => "NeoForge",
        GameLoader::Quilt => "Quilt",
        GameLoader::Fabric => "Fabric",
        GameLoader::Ornithe => "Ornithe",
    }
    .to_string()
}

/// The header's second line: "<version> release", as in the mockup.
fn subtitle(mc_version: &str) -> String {
    if mc_version.is_empty() {
        String::new()
    } else {
        if crate::i18n::rtl() {
            format!("{} {mc_version}", crate::i18n::t("oneclient.home.release"))
        } else {
            format!("{mc_version} {}", crate::i18n::t("oneclient.home.release"))
        }
    }
}

/// A line of mockup text, positioned by its vertical centre like the mockup's
/// zero-line-height absolute boxes.
#[allow(clippy::too_many_arguments)]
fn text_at(
    x: f32,
    y_center: f32,
    size: f32,
    weight: f32,
    spacing: f32,
    color: (u8, u8, u8),
    content: &str,
    s: f32,
    _alpha: f32,
    width: f32,
) -> impl IntoElement {
    let h = size * 1.25;
    rect()
        .width(Size::px(width * s))
        .height(Size::px(h * s))
        .position(Position::new_absolute().top(y_center - h * 0.5 * s).left(x))
        .child(plain(size, weight, spacing, color, content, s))
}

fn plain(
    size: f32,
    weight: f32,
    spacing: f32,
    color: (u8, u8, u8),
    content: &str,
    s: f32,
) -> impl IntoElement {
    // Arabic letters join, so the mockup's letter spacing would pull them apart. The boxes
    // keep the mockup's own alignment: the design does not change, only the language does.
    let rtl = crate::i18n::rtl();
    label()
        .text(content.to_string())
        .font_family(font())
        .font_size(size * s)
        .font_weight(FontWeight::from(weight as i32))
        .letter_spacing(if rtl { 0. } else { spacing * s })
        // the mockup places every label at a measured spot; the window-wide right alignment
        // would pull it out of the box the mockup drew, so the design keeps its own edge
        .text_align(TextAlign::Left)
        .line_height(1.25)
        .max_lines(1)
        .color(Color::from_rgb(color.0, color.1, color.2))
}
fn menu_backdrop(mut open: State<bool>) -> impl IntoElement {
    rect()
        .width(Size::fill())
        .height(Size::fill())
        .position(Position::new_absolute())
        .on_press(move |_| open.set(false))
}

fn menu_panel(x: f32, y: f32, w: f32, s: f32, rows: Vec<Element>) -> impl IntoElement {
    let mut panel = rect()
        .vertical()
        .width(Size::px(w))
        .position(Position::new_absolute().top(y).left(x))
        .corner_radius(CornerRadius::new_all(12. * s))
        .background(Color::from_argb(247, 10, 10, 14))
        .border(
            Border::new()
                .fill(Color::from_argb(30, 255, 255, 255))
                .width(1. * s),
        )
        .padding(Gaps::new_symmetric(6. * s, 0.))
        .overflow(Overflow::Clip);
    for row in rows {
        panel = panel.child(row);
    }
    panel
}

fn menu_row(
    name: String,
    note: String,
    picked: bool,
    s: f32,
    on_pick: impl FnMut(Event<PressEventData>) + 'static,
) -> Element {
    let color = if picked {
        Color::from_rgb(GREEN.0, GREEN.1, GREEN.2)
    } else {
        Color::from_rgb(214, 214, 222)
    };
    rect()
        .horizontal()
        .width(Size::fill())
        .height(Size::px(30. * s))
        .cross_align(Alignment::Center)
        .spacing(10. * s)
        .padding(Gaps::new_symmetric(0., 13. * s))
        .on_press(on_pick)
        .child(
            label()
                .text(name)
                .font_family(font())
                .font_size(14. * s)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .color(color),
        )
        .maybe_child((!note.is_empty()).then(|| {
            label()
                .text(note)
                .font_family(font())
                .font_size(12. * s)
                .max_lines(1)
                .color(Color::from_rgb(104, 104, 116))
                .into_element()
        }))
        .into_element()
}

fn mod_list(ox: f32, oy: f32, s: f32, mods: &[(String, String)]) -> impl IntoElement {
    // the row under the pointer takes its hover state, the way the design's rows do
    let mut hovered = use_state(|| None::<usize>);
    // Four rows fit the design's window; the rest are reachable by wheel and by
    // dragging the bar, which is what the four-row window is for.
    let rows = mods.len().clamp(1, 9);
    let mut list = rect()
        .width(Size::px(492. * s))
        .height(Size::px(rows as f32 * 61. * s));

    for (i, (name, version)) in mods.iter().take(9).enumerate() {
        let name = name.clone();
        let version = version.clone();
        let top = i as f32 * 61. * s;
        let lit = *hovered.read() == Some(i);
        list = list.child(
            rect()
                .width(Size::px(492. * s))
                .height(Size::px(52. * s))
                .position(Position::new_absolute().top(top).left(0.))
                .corner_radius(CornerRadius::new_all(12. * s))
                .background(Color::from_argb(if lit { 26 } else { 8 }, 255, 255, 255))
                .border(
                    Border::new()
                        .fill(Color::from_argb(if lit { 58 } else { 17 }, 255, 255, 255))
                        .width(1. * s),
                )
                .on_pointer_enter(move |_| {
                    if *hovered.peek() != Some(i) {
                        sound::play(Cue::Hover);
                    }
                    hovered.set(Some(i))
                })
                .on_pointer_leave(move |_| {
                    if *hovered.peek() == Some(i) {
                        hovered.set(None);
                    }
                })
                .child(
                    rect()
                        .width(Size::px(6. * s))
                        .height(Size::px(6. * s))
                        .position(Position::new_absolute().top(23. * s).left(20. * s))
                        .corner_radius(CornerRadius::new_all(3. * s))
                        .background(Color::from_argb(235, GREEN.0, GREEN.1, GREEN.2)),
                )
                .child(
                    rect()
                        .width(Size::px(380. * s))
                        .height(Size::px(20. * s))
                        .position(Position::new_absolute().top(18. * s).left(38. * s))
                        .child(
                            label()
                                .text(name)
                                .font_family(font())
                                .font_size(15. * s)
                                // the mod's own name is written in Latin, in the column the
                                // design gave it, whatever the launcher's language is
                                .text_align(TextAlign::Left)
                                .line_height(1.25)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(Color::from_rgb(214, 214, 222)),
                        ),
                )
                .child(
                    rect()
                        .width(Size::px(100. * s))
                        .height(Size::px(20. * s))
                        .horizontal()
                        .main_align(Alignment::End)
                        .position(Position::new_absolute().top(19. * s).left(380. * s))
                        .child(
                            label()
                                .text(version)
                                .font_family(font())
                                .font_size(13. * s)
                                .text_align(TextAlign::Left)
                                .line_height(1.25)
                                .max_lines(1)
                                .color(Color::from_rgb(104, 104, 116)),
                        ),
                ),
        );
    }
    rect()
        .width(Size::px(512. * s))
        .height(Size::px(235. * s))
        .position(Position::new_absolute().top(oy + 501. * s).left(ox + 470. * s))
        .child(
            ScrollView::new()
                .width(Size::px(512. * s))
                .height(Size::px(235. * s))
                .direction(Direction::Vertical)
                .show_scrollbar(true)
                .auto_hide_scrollbars(false)
                .scroll_with_arrows(true)
                .child(list),
        )
}

// ---------------------------------------------------------------- Skia layer

fn ms_square(x: f32, y: f32, s: f32, color: (u8, u8, u8)) -> impl IntoElement {
    rect()
        .width(Size::px(7. * s))
        .height(Size::px(7. * s))
        .position(Position::new_absolute().top(y).left(x))
        .background(Color::from_rgb(color.0, color.1, color.2))
}

/// The AClinte mark, the geometry the 0.1.0 build drew and the intro spins: a square,
/// a diamond and a circle, each stroked three times (5.2 units at 0.10, 2.6 at 0.16,
/// 1.7 solid), round joins and caps, in the launcher's lime. The square and the diamond
/// counter-rotate, which is the spin; the circle is symmetric so it does not need to.
fn paint_mark(
    canvas: &skia_safe::Canvas,
    cx: f32,
    cy: f32,
    unit: f32,
    angle_a: f32,
    angle_b: f32,
    alpha: f32,
) {
    if alpha <= 0.001 {
        return;
    }
    let quarter = std::f32::consts::FRAC_PI_2;
    for (width_units, opacity) in [(5.2f32, 0.10f32), (2.6, 0.16), (1.7, 1.0)] {
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(width_units * unit);
        paint.set_stroke_cap(PaintCap::Round);
        paint.set_stroke_join(PaintJoin::Round);
        paint.set_color(SkColor::from_argb(
            (255. * opacity * alpha).round().clamp(0., 255.) as u8,
            GREEN.0,
            GREEN.1,
            GREEN.2,
        ));

        // the square: its corners sit on a 101.2 circle, 45 degrees off the axes
        let mut square = PathBuilder::new();
        for i in 0..4 {
            let a = std::f32::consts::FRAC_PI_4 + angle_a + i as f32 * quarter;
            let (x, y) = (cx + 101.2 * unit * a.cos(), cy + 101.2 * unit * a.sin());
            if i == 0 {
                square.move_to((x, y));
            } else {
                square.line_to((x, y));
            }
        }
        square.close();
        canvas.draw_path(&square.detach(), &paint);

        // the diamond: the same circle, on the axes
        let mut diamond = PathBuilder::new();
        for i in 0..4 {
            let a = angle_b + i as f32 * quarter;
            let (x, y) = (cx + 101.2 * unit * a.cos(), cy + 101.2 * unit * a.sin());
            if i == 0 {
                diamond.move_to((x, y));
            } else {
                diamond.line_to((x, y));
            }
        }
        diamond.close();
        canvas.draw_path(&diamond.detach(), &paint);

        canvas.draw_circle((cx, cy), 33. * unit, &paint);
    }
}

fn paint_decor(
    canvas: &skia_safe::Canvas,
    images: &mut Images,
    t: f32,
    bg_alpha: f32,
    home_alpha: f32,
    s: f32,
    ox: f32,
    oy: f32,
    vw: f32,
    vh: f32,
) {
    // background art: it covers the window, so no window size can leave a bare edge
    if let Some(bg) = images.background() {
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_alpha_f(bg_alpha.clamp(0., 1.));
        let (iw, ih) = (bg.width() as f32, bg.height() as f32);
        let (w, h) = if vw > 0. && vh > 0. { (vw, vh) } else { (DW * s, DH * s) };
        let cover = (w / iw).max(h / ih);
        let src_w = w / cover;
        let src_h = h / cover;
        let sx = (iw - src_w) * 0.5;
        let sy = (ih - src_h) * 0.5;
        let dst = SkRect::new(0., 0., w, h);
        let src = SkRect::new(sx, sy, sx + src_w, sy + src_h);
        canvas.draw_image_rect_with_sampling_options(
            bg,
            Some((&src, SrcRectConstraint::Strict)),
            dst,
            SamplingOptions::from(FilterMode::Linear),
            &paint,
        );
    }

    // the mockup's green radial glow
    let gx = ox + 720. * s;
    let gy = oy + 337.5 * s;
    let radius = 228. * s;
    // the mockup's own gradient stops, so the falloff matches it exactly
    let colors = [
        SkColor::from_argb((14 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((13 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((11 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((10 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((9 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((7 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((6 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((5 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((5 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((4 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((3 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((2 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((2 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((1 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((1 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((1 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((0 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((0 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((0 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((0 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
        SkColor::from_argb((0 as f32 * home_alpha).round() as u8, GREEN.0, GREEN.1, GREEN.2),
    ];
    let positions = [0.0000, 0.0500, 0.1000, 0.1500, 0.2000, 0.2500, 0.3000, 0.3500, 0.4000, 0.4500, 0.5000, 0.5500, 0.6000, 0.6500, 0.7000, 0.7500, 0.8000, 0.8500, 0.9000, 0.9500, 1.0000];
    if let Some(shader) = gradient_shader::radial(
        (gx, gy),
        radius,
        &colors[..],
        Some(&positions[..]),
        TileMode::Clamp,
        None,
        None,
    ) {
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        canvas.draw_circle((gx, gy), radius, &paint);
    }

    // character: nothing until its walk-in starts. The figure is one flat image cut
    // from the design, so the walk is that image taken apart at its own joints: two legs
    // swung from the hips, the body over them, the head on the neck. It walks in from
    // behind the frame's edge and settles, then it lives: breathing, looking around,
    // blinking.
    if t >= CHAR0
        && let Some(image) = images.character()
    {
        let u = clamp01((t - CHAR0) / CHAR_WALK);
        let slide = CHAR_SLIDE * (1. - eo(u));
        let alpha = clamp01((t - CHAR0) / 0.22);
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_alpha_f(alpha);

        // the walk: a step a little over twice a second, easing out as it arrives, and
        // the body dropping onto each foot twice per cycle
        let walking = 1. - eio(u);
        let phase = (t - CHAR0) * TWO * 1.15;
        let swing = 9. * walking;
        let left_deg = phase.sin() * swing;
        let right_deg = -left_deg;
        let step_bob = (phase * 2.).sin().abs() * 3.5 * walking;

        // once it has arrived: breathing as a scale about the feet, so they stay planted
        // while the chest rises a pixel or two, a lean, and a head turn of its own. Every
        // one of them is zero at rest and fades in over IDLE_IN, so the settled figure is
        // still the design's own pixels in the design's own place.
        let idle = if idle_on() {
            clamp01((t - (CHAR0 + CHAR_WALK)) / IDLE_IN)
        } else {
            0.
        };
        let it = (t - (CHAR0 + CHAR_WALK)).max(0.);
        let breath = (it * TWO / BREATH_S).sin() * idle;
        let sway = idle_sway(it) * idle;
        let head_turn = idle_head(it) * idle;

        let left = CHAR_LEFT + slide;
        let top = CHAR_TOP - step_bob;
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        let src = SkRect::new(0., 0., iw, ih);
        let dst = SkRect::new(
            ox + left * s,
            oy + top * s,
            ox + (left + CHAR_W) * s,
            oy + (top + CHAR_H) * s,
        );
        // the whole figure's pivot: the middle of the feet, in window pixels
        let (px, py) = (ox + (left + CHAR_W * 0.5) * s, oy + (top + CHAR_H) * s);

        // One part of the sprite: a slice of the image in its own pixels, turned about a
        // joint of its own, under the whole figure's breath and lean.
        let part = |clip: (f32, f32, f32, f32), joint: (f32, f32), deg: f32| {
            let (x0, y0) = (
                ox + (left + clip.0 / iw * CHAR_W) * s,
                oy + (top + clip.1 / ih * CHAR_H) * s,
            );
            let (x1, y1) = (
                ox + (left + clip.2 / iw * CHAR_W) * s,
                oy + (top + clip.3 / ih * CHAR_H) * s,
            );
            let (jx, jy) = (
                ox + (left + joint.0 / iw * CHAR_W) * s,
                oy + (top + joint.1 / ih * CHAR_H) * s,
            );
            canvas.save();
            canvas.translate((px, py));
            canvas.rotate(sway, None);
            canvas.scale((1. + 0.0012 * breath, 1. + 0.0038 * breath));
            canvas.translate((-px, -py));
            canvas.clip_rect(SkRect::new(x0, y0, x1, y1), ClipOp::Intersect, true);
            canvas.translate((jx, jy));
            canvas.rotate(deg, None);
            canvas.translate((-jx, -jy));
            canvas.draw_image_rect_with_sampling_options(
                &image,
                Some((&src, SrcRectConstraint::Strict)),
                dst,
                SamplingOptions::from(FilterMode::Linear),
                &paint,
            );
            canvas.restore();
        };

        // legs first, then the body over their tops and the head over the collar, so
        // every joint stays covered and no seam shows when a part swings
        part((34., 426., 101., 680.), (70., 434.), left_deg);
        part((99., 426., 178., 680.), (130., 434.), right_deg);
        part((0., 174., 210., 452.), (105., 300.), 0.);
        part((0., 0., 210., 198.), (105., 190.), head_turn);

        // the eyes are the only bright pixels on the face, so closing them is covering
        // their two rects with the face colour the sprite already uses around them
        if idle > 0. && idle_blink(it) {
            let mut lid = Paint::default();
            lid.set_anti_alias(false);
            lid.set_color(SkColor::from_argb(255, FACE.0, FACE.1, FACE.2));
            lid.set_alpha_f(alpha);
            for (x0, y0, x1, y1) in CHAR_EYES {
                canvas.draw_rect(
                    SkRect::new(
                        ox + (left + x0 / iw * CHAR_W) * s,
                        oy + (top + y0 / ih * CHAR_H) * s,
                        ox + (left + x1 / iw * CHAR_W) * s,
                        oy + (top + y1 / ih * CHAR_H) * s,
                    ),
                    &lid,
                );
            }
        }
    }

    // the mark: our own logo, scaled and spun by the intro
    let pose = mark_pose(t);
    if pose.alpha <= 0.001 {
        return;
    }
    // the artwork spans 207.6 of the mark's units and fills 92% of the design's 84px
    // box, the same proportion the icon assets use, so header, intro and icon agree
    let unit = (LOGO_W * 0.92 * s * (pose.r / HEAD_R)) / 207.6;
    paint_mark(
        canvas,
        ox + pose.x * s,
        oy + pose.y * s,
        unit,
        pose.angle_a,
        pose.angle_b,
        pose.alpha,
    );
}
