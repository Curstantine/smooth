//! One screen: its two windows, the islands and whatever is open above them.
use crate::clips::Flight;
use crate::layout;
use crate::state::*;
use crate::surface::{px, Cx, Place, Surface};
use crate::ui::{Ctx, Spot};
use crate::views;
use crate::win;
use smooth_compose::parts::{Frame, Lens};
use smooth_compose::play::{Away, Carrier, Held, Touch};
use smooth_compose::{Backdrop, Bitmap, Gfx, GlassStyle, Layer, Thumbs};
use smooth_core::color::{Color, Palette};
use smooth_core::config::{Edge, Hide, Island};
use smooth_core::{rect, Rect};
use smooth_motion::Motion;
use smooth_platform::taskbar::Strip;
use smooth_platform::util::Monitor;
use smooth_platform::wins::Landing;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;

/// Something open on a screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub what: What,
    pub monitor: isize,
    /// What it belongs to: an island, a button, the point of a click.
    pub from: Rect,
}

/// A window taken from the bar by its picture, on its way to another place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cargo {
    pub win: isize,
    /// The pointer, on the desktop, and where on the picture it holds it, in units of the interface.
    pub at: (i32, i32),
    pub grip: (f32, f32),
    /// The part of the desktop where letting go puts it back.
    pub home: Rect,
    /// Where it goes when it is let go now, if anywhere.
    pub to: Option<Landing>,
}

/// Which island a panel grows out of, if it does.
pub fn grows_from(st: &State, w: &What) -> Option<Island> {
    if st.cfg.bar.floating_panels || st.cfg.bar.bar_mode {
        None
    } else {
        panel_owner(w)
    }
}

/// The island that normally expands, even when the panel is set to float.
pub fn panel_owner(w: &What) -> Option<Island> {
    match w {
        What::Home | What::Start | What::Code | What::Clips | What::Shot | What::Update => Some(Island::Pill),
        What::Quick(_) | What::Calendar => Some(Island::Status),
        _ => None,
    }
}
pub fn in_the_middle(w: &What) -> bool {
    matches!(w, What::Settings(_) | What::Welcome(_) | What::Switcher)
}

/// How much of the bar a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Here,
    /// Only the pill, because it has something to say.
    Pill,
    /// Nothing of it, but there is a panel in the middle of the screen.
    Panel,
    /// Nothing at all, and the window is gone too.
    Gone,
}

/// What decides about that.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scene {
    /// The bar is not wanted right now.
    pub away: bool,
    /// The pointer called it back.
    pub revealed: bool,
    /// Something belonging to the bar is open.
    pub used: bool,
    pub middle: bool,
    pub news: bool,
}
impl Side {
    pub fn of(s: Scene) -> Side {
        match s {
            _ if !s.away || s.revealed || s.used => Side::Here,
            _ if s.news => Side::Pill,
            _ if s.middle => Side::Panel,
            _ => Side::Gone,
        }
    }
    pub fn shows(self, i: Island) -> bool {
        match self {
            Side::Here => true,
            Side::Pill => i == Island::Pill,
            Side::Panel | Side::Gone => false,
        }
    }
    pub fn shows_key(self, k: BarKey) -> bool {
        match k {
            BarKey::TopBar => self == Side::Here,
            BarKey::Island(i) => self.shows(i),
        }
    }
}

#[derive(Default, Clone)]
pub struct Shown {
    pub panel: Option<Panel>,
    pub menu: Option<Panel>,
    pub tip: Option<Panel>,
    /// The colour preview outlives hover and the bar itself.
    pub picker: Option<Panel>,
    /// An island under the pointer while it is being dragged, and the pointer's place.
    pub held: Option<(Island, f32)>,
    pub cargo: Option<Cargo>,
}

/// An entry in `Overlay::bar`: either the merged full-width top bar or an individual island/dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarKey {
    TopBar,
    Island(Island),
}
impl BarKey {
    pub fn slot(self) -> Slot {
        match self {
            BarKey::TopBar => Slot::TopBar,
            BarKey::Island(i) => Slot::Bar(i),
        }
    }
}

/// The layers of a screen, from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Menu,
    Sheet,
    Pop,
    TopBar,
    Bar(Island),
}

pub struct Overlay {
    pub m: Monitor,
    pub scale: f32,
    pub ctx: Ctx,
    pub show: isize,
    pub input: isize,
    pub input_bounds: (i32, i32, i32, i32),
    gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    /// The islands, and what opens above them.
    bars: ContainerVisual,
    panels: ContainerVisual,
    touch: Touch,
    style: GlassStyle,
    wall: Option<Layer>,
    lens: Lens,
    thumbs: Thumbs,
    thumbs_at: Option<Instant>,
    thumbs_for: Vec<(isize, Rect)>,
    strip: Option<Strip>,
    dock_strip: Option<Strip>,
    strip_at: Option<Instant>,
    pub bar: Vec<(BarKey, Surface)>,
    top_sections: Vec<(Island, Rect)>,
    /// Sampled header colour for the adaptive top bar on this screen.
    bar_color: Option<Color>,
    /// Sampled wallpaper top-strip colour for the translucent top bar on this screen.
    wall_bar_color: Option<Color>,
    /// Last palette rendered into the top bar surface.
    bar_pal: Option<Palette>,
    /// Whether the top bar currently renders a subtle drop shadow behind white text.
    bar_shadow: bool,
    /// What takes each of them over the edge and back.
    carriers: Vec<(BarKey, Carrier)>,
    pop: Option<Surface>,
    sheet: Option<Surface>,
    menu: Option<Surface>,
    tip: Option<Surface>,
    /// The picture under the pointer, and the outline and the shade of the place the window goes to.
    cargo: Option<Surface>,
    target: Option<[Frame; 2]>,
    leaving: Vec<(Surface, Option<Carrier>)>,
    /// Drag previews fading out after a drop, and when to remove them.
    fading_drags: Vec<(ContainerVisual, Instant)>,
    /// Only one screenshot can own the pill. Fading clipboard drags are independent.
    shot_flight: Option<ContainerVisual>,
    /// What is being dragged out of the stash.
    held: Option<Held>,
    region: Vec<(i32, i32, i32, i32, i32)>,
    pub side: Side,
    pub dock_side: Side,
    /// The pill is out without the others, so it takes the middle of the screen.
    alone: bool,
    /// What was out of sight goes to its new place unseen.
    unseen: bool,
    /// Something is full screen here, and the edge belongs to it.
    kept_off: bool,
    hide_at: Option<Instant>,
}

impl Overlay {
    pub fn new(gfx: &Rc<Gfx>, st: &State, m: &Monitor) -> Result<Overlay> {
        let (show, input) = win::pair(m.x, m.y, m.w, m.h)?;
        Self::inside(gfx, st, m, show, input).inspect_err(|_| {
            win::destroy(input);
            win::destroy(show);
        })
    }
    fn inside(gfx: &Rc<Gfx>, st: &State, m: &Monitor, show: isize, input: isize) -> Result<Overlay> {
        let scale = m.scale * st.cfg.general.size.factor();
        let c = &gfx.compositor;
        // Not the topmost layer: live pictures of windows go above it.
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(smooth_platform::util::hwnd(show), false)? };
        let root = c.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let (bars, panels) = (c.CreateContainerVisual()?, c.CreateContainerVisual()?);
        let glow = st.pal.accent;
        let touch = Touch::new(gfx, (620.0 * scale, 150.0 * scale), glow.alpha(0.55))?;
        root.Children()?.InsertAtTop(&touch.visual)?;
        root.Children()?.InsertAtTop(&bars)?;
        root.Children()?.InsertAtTop(&panels)?;
        let o = Overlay {
            ctx: Ctx { apps: 0, monitor: m.id, w: m.w as f32 / scale, h: m.h as f32 / scale },
            m: m.clone(),
            scale,
            show,
            input,
            input_bounds: (0, 0, 1, 1),
            gfx: gfx.clone(),
            _target: target,
            bars,
            panels,
            touch,
            style: GlassStyle::new(gfx, Backdrop::Solid, scale, Self::shadow(st))?,
            wall: None,
            lens: Lens::new(gfx)?,
            thumbs: Thumbs::new(show),
            thumbs_at: None,
            thumbs_for: vec![],
            strip: None,
            dock_strip: None,
            strip_at: None,
            bar: vec![],
            top_sections: vec![],
            bar_color: None,
            wall_bar_color: None,
            bar_pal: None,
            bar_shadow: false,
            carriers: vec![],
            pop: None,
            sheet: None,
            menu: None,
            tip: None,
            cargo: None,
            target: None,
            leaving: vec![],
            fading_drags: vec![],
            shot_flight: None,
            held: None,
            region: vec![],
            side: Side::Here,
            dock_side: Side::Here,
            alone: false,
            unseen: false,
            kept_off: false,
            hide_at: None,
        };
        win::visible(show, true);
        win::visible(input, true);
        Ok(o)
    }
    /// Whether this bar surface should currently be visible and clickable.
    pub fn shows(&self, st: &State, k: BarKey) -> bool {
        if st.cfg.bar.bar_mode && k == BarKey::Island(Island::Apps) {
            self.dock_side == Side::Here
        } else {
            self.side.shows_key(k)
        }
    }
    /// Whether this screen currently has a dock surface (absent when Start is hidden and no apps exist).
    pub fn has_dock(&self) -> bool {
        self.bar.iter().any(|b| b.0 == BarKey::Island(Island::Apps))
    }
    fn both_gone(&self) -> bool {
        self.side == Side::Gone && self.dock_side == Side::Gone
    }
    fn top_bar_pal(&self, st: &State) -> Palette {
        if !st.cfg.bar.bar_mode {
            return st.pal;
        }
        let solid = matches!(self.style.backdrop, Backdrop::Solid);
        let bg = resolve_top_bar_bg(st.cfg.bar.bar_mode, st.cfg.bar.match_window, solid, self.bar_color, self.wall_bar_color).unwrap_or(st.pal.solid);
        Palette::for_bg(bg, st.base_accent(), st.cfg.look.tint)
    }
    fn top_bar_shadow(&self, st: &State, pal: &Palette) -> bool {
        top_bar_has_shadow(st.cfg.bar.bar_mode, st.cfg.bar.match_window, matches!(self.style.backdrop, Backdrop::Solid), self.bar_color, pal.dark)
    }
    pub fn set_bar_color(&mut self, st: &State, motion: Motion, color: Option<Color>) {
        let same = match (self.bar_color, color) {
            (Some(cur), Some(next)) => smooth_core::color::color_close(cur, next),
            (a, b) => a == b,
        };
        let prev_bar_color = self.bar_color;
        self.bar_color = color;
        let new_pal = self.top_bar_pal(st);
        let new_shadow = self.top_bar_shadow(st, &new_pal);
        if same && self.bar_pal == Some(new_pal) && self.bar_shadow == new_shadow {
            self.bar_color = prev_bar_color;
            return;
        }
        let dur = if motion.reduced { Duration::ZERO } else { Duration::from_millis(180) };
        if let Some((_, s)) = self.bar.iter_mut().find(|b| b.0 == BarKey::TopBar) {
            let _ = s.glass.match_color(color.filter(|_| st.cfg.bar.match_window), dur);
            if self.bar_pal != Some(new_pal) {
                let cx = Cx { gfx: &self.gfx, st, pal: new_pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: new_shadow };
                let _ = s.redo(&cx, &self.style);
                self.bar_pal = Some(new_pal);
                self.bar_shadow = new_shadow;
            } else if self.bar_shadow != new_shadow {
                let _ = s.page.set_shadow(new_shadow, self.scale);
                self.bar_shadow = new_shadow;
            }
        }
    }
    pub fn set_wall_bar_color(&mut self, st: &State, motion: Motion, color: Option<Color>) {
        let same = match (self.wall_bar_color, color) {
            (Some(cur), Some(next)) => smooth_core::color::color_close(cur, next),
            (a, b) => a == b,
        };
        let prev_wall_color = self.wall_bar_color;
        self.wall_bar_color = color;
        let new_pal = self.top_bar_pal(st);
        let new_shadow = self.top_bar_shadow(st, &new_pal);
        if same && self.bar_pal == Some(new_pal) && self.bar_shadow == new_shadow {
            self.wall_bar_color = prev_wall_color;
            return;
        }
        if let Some((_, s)) = self.bar.iter_mut().find(|b| b.0 == BarKey::TopBar) {
            if self.bar_pal != Some(new_pal) {
                let cx = Cx { gfx: &self.gfx, st, pal: new_pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: new_shadow };
                let _ = s.redo(&cx, &self.style);
                self.bar_pal = Some(new_pal);
                self.bar_shadow = new_shadow;
            } else if self.bar_shadow != new_shadow {
                let _ = s.page.set_shadow(new_shadow, self.scale);
                self.bar_shadow = new_shadow;
            }
        }
    }
    fn shadow(st: &State) -> f32 {
        if st.pal.dark {
            0.45
        } else {
            0.35
        }
    }
    /// Pixels of the window as units of the interface.
    pub fn point(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scale, y as f32 / self.scale)
    }
    /// Pixels of the desktop as units of the interface on this screen.
    pub fn desktop_point(&self, sx: i32, sy: i32) -> (f32, f32) {
        self.point(sx - self.m.x, sy - self.m.y)
    }

    /// Glass made of a blurred picture of the wallpaper; `None` for live blur or a plain colour.
    pub fn restyle(&mut self, st: &State, motion: Motion, solid: bool, wall: Option<&Rc<Bitmap>>) -> Result<()> {
        let backdrop = match wall {
            _ if solid => Backdrop::Solid,
            Some(b) => {
                let l = self.gfx.layer()?;
                l.paint(b.w as f32, b.h as f32, 1.0, |p| p.image(b, p.area(), 0.0, 1.0))?;
                l.stretch()?;
                let brush = l.brush().cast()?;
                self.wall = Some(l);
                Backdrop::Wallpaper(brush)
            }
            None => Backdrop::Live,
        };
        self.style = GlassStyle::new(&self.gfx, backdrop, self.scale, Self::shadow(st))?;
        let top_pal = self.top_bar_pal(st);
        let top_shadow = self.top_bar_shadow(st, &top_pal);
        let cx = Cx { gfx: &self.gfx, st, pal: st.pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: false };
        let top_cx = Cx { gfx: &self.gfx, st, pal: top_pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: top_shadow };
        for (k, s) in &mut self.bar {
            s.redo(if *k == BarKey::TopBar { &top_cx } else { &cx }, &self.style)?;
            if *k == BarKey::TopBar {
                let _ = s.glass.match_color(self.bar_color.filter(|_| st.cfg.bar.match_window), Duration::ZERO);
                self.bar_pal = Some(top_pal);
                self.bar_shadow = top_shadow;
            }
        }
        for s in [&mut self.pop, &mut self.sheet, &mut self.menu, &mut self.tip, &mut self.cargo].into_iter().flatten() {
            s.redo(&cx, &self.style)?;
        }
        self.target = None;
        Ok(())
    }

    /// Keep maximised windows off the bar.
    pub fn reserve(&mut self, st: &State, allow: bool) {
        if !allow {
            self.strip = None;
            self.dock_strip = None;
            self.strip_at = None;
            return;
        }
        if st.cfg.bar.bar_mode {
            let top_on = st.cfg.bar.hide == Hide::Never;
            let dock_on = st.cfg.bar.dock_hide == Hide::Never;
            if top_on {
                let top_h = (layout::TOP_STRIP * self.scale).round() as i32;
                self.strip.get_or_insert_with(|| Strip::new(self.show, win::STRIP)).set(&self.m, true, top_h);
            } else {
                self.strip = None;
            }
            if dock_on {
                let dock_h = (layout::DOCK_STRIP * self.scale).round() as i32;
                self.dock_strip.get_or_insert_with(|| Strip::new(self.input, win::STRIP)).set(&self.m, false, dock_h);
            } else {
                self.dock_strip = None;
            }
            self.strip_at = (top_on || dock_on).then(Instant::now);
        } else {
            self.dock_strip = None;
            if st.cfg.bar.hide == Hide::Never {
                let height = (layout::STRIP * self.scale).round() as i32;
                self.strip.get_or_insert_with(|| Strip::new(self.show, win::STRIP)).set(&self.m, st.cfg.bar.edge == Edge::Top, height);
                self.strip_at = Some(Instant::now());
            } else {
                self.strip = None;
                self.strip_at = None;
            }
        }
    }
    /// Re-apply the reserved strip if Explorer dropped it from this screen's work area.
    pub fn check_strip(&mut self, st: &State) {
        if (self.strip.is_none() && self.dock_strip.is_none()) || self.strip_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        if let Some(w) = smooth_platform::taskbar::work_area(self.m.id) {
            let uncovered = if st.cfg.bar.bar_mode {
                let top_h = (layout::TOP_STRIP * self.scale).round() as i32;
                let dock_h = (layout::DOCK_STRIP * self.scale).round() as i32;
                self.strip.is_some() && smooth_platform::taskbar::strip_uncovered(w, &self.m, true, top_h)
                    || self.dock_strip.is_some() && smooth_platform::taskbar::strip_uncovered(w, &self.m, false, dock_h)
            } else {
                let height = (layout::STRIP * self.scale).round() as i32;
                let top = st.cfg.bar.edge == Edge::Top;
                self.strip.is_some() && smooth_platform::taskbar::strip_uncovered(w, &self.m, top, height)
            };
            if uncovered {
                self.reserve(st, true);
            }
        }
    }
    /// The part of the monitor the bar needs, down to the edge: `left, top, right, bottom`.
    pub fn area(&self, st: &State) -> (i32, i32, i32, i32) {
        let (m, h) = (&self.m, ((layout::STRIP + 4.0 - layout::MARGIN) * self.scale).round() as i32);
        match st.cfg.bar.bar_edge() {
            Edge::Bottom => (m.x, m.y + m.h - h, m.x + m.w, m.y + m.h),
            Edge::Top => (m.x, m.y, m.x + m.w, m.y + h),
        }
    }
    /// The monitor region occupied by the full-width top bar in bar mode.
    pub fn top_area(&self) -> (i32, i32, i32, i32) {
        let m = &self.m;
        let top_h = (layout::TOP_STRIP * self.scale).round() as i32;
        (m.x, m.y, m.x + m.w, m.y + top_h)
    }
    /// The monitor region occupied by the floating bottom dock in bar mode.
    pub fn dock_area(&self) -> (i32, i32, i32, i32) {
        let m = &self.m;
        match self.island(Island::Apps) {
            Some(r) => {
                let x = (r.x * self.scale).round() as i32;
                let y = (r.y * self.scale).round() as i32;
                let right = (r.right() * self.scale).round() as i32;
                (m.x + x, m.y + y, m.x + right, m.y + m.h)
            }
            None => {
                let h = ((layout::DOCK_STRIP + 4.0 - layout::DOCK_MARGIN) * self.scale).round() as i32;
                (m.x, m.y + m.h - h, m.x + m.w, m.y + m.h)
            }
        }
    }
    /// Horizontal pixel span `[left, right]` of the bottom dock relative to this monitor, if present.
    pub fn dock_span(&self) -> Option<(i32, i32)> {
        span_px(self.island(Island::Apps)?, self.scale, self.m.w)
    }
    pub fn forget_strip(&mut self) {
        self.strip = None;
        self.dock_strip = None;
        self.strip_at = None;
    }

    /// Bring everything on this screen in line with the state.
    pub fn refresh(&mut self, st: &State, motion: Motion, shown: &Shown, dirty: u32) -> Result<()> {
        let sh = self.gfx.shared.clone();
        let mine = |p: &Option<Panel>| p.clone().filter(|p| p.monitor == self.m.id);
        let (panel, menu, tip) = (mine(&shown.panel), mine(&shown.menu), mine(&shown.picker).or_else(|| mine(&shown.tip)));
        let grown = panel.as_ref().and_then(|p| Some((grows_from(st, &p.what)?, views::size(st, &sh, self.ctx, &p.what))));
        let hold = matches!(panel.as_ref().map(|p| &p.what), Some(What::Calendar)).then_some(1.0);
        let places: Vec<(BarKey, Rect)> = if st.cfg.bar.bar_mode {
            self.top_sections = layout::top_bar_sections(st, &sh, self.ctx);
            let mut v = vec![(BarKey::TopBar, layout::top_bar_rect(self.ctx))];
            if let Some(dock) = layout::dock_rect(st, &sh, &mut self.ctx) {
                v.push((BarKey::Island(Island::Apps), dock));
            }
            if self.alone {
                let (pw, ph) = views::bar::size(st, &sh, self.ctx, Island::Pill);
                v.push((BarKey::Island(Island::Pill), rect(((self.ctx.w - pw) / 2.0).round(), layout::MARGIN, pw, ph)));
            }
            v
        } else {
            self.top_sections.clear();
            let mut places = layout::islands_with_hold(st, &sh, &mut self.ctx, grown, hold);
            // Adding a pin changes the width of the whole bar. Keep the switches under the pointer.
            if matches!(panel.as_ref().map(|p| &p.what), Some(What::Quick(Quick::Tray))) {
                let old = self.surface(Slot::Bar(Island::Status)).filter(|s| s.what == What::Quick(Quick::Tray));
                if let (Some(old), Some((_, new))) = (old, places.iter().find(|p| p.0 == Island::Status)) {
                    let dx = old.rect.x - new.x;
                    places.retain_mut(|(i, r)| {
                        r.x += dx;
                        *i == Island::Status || (r.x >= layout::MARGIN && r.right() <= self.ctx.w - layout::MARGIN)
                    });
                }
            }
            if self.alone {
                if let Some(p) = places.iter_mut().find(|p| p.0 == Island::Pill) {
                    p.1.x = ((self.ctx.w - p.1.w) / 2.0).round();
                }
            }
            if let Some((i, x)) = shown.held {
                if let Some(p) = places.iter_mut().find(|p| p.0 == i) {
                    p.1.x = x - p.1.w / 2.0;
                }
            }
            places.into_iter().map(|(i, r)| (BarKey::Island(i), r)).collect()
        };
        let edge_of = |k: BarKey| match k {
            BarKey::TopBar => (0.5, 0.0),
            BarKey::Island(i) => {
                if st.cfg.bar.island_edge(i) == Edge::Bottom {
                    (0.5, 1.0)
                } else {
                    (0.5, 0.0)
                }
            }
        };
        let top_pal = self.top_bar_pal(st);
        let top_shadow = self.top_bar_shadow(st, &top_pal);
        let cx = Cx { gfx: &self.gfx, st, pal: st.pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: false };
        let top_cx = Cx { gfx: &self.gfx, st, pal: top_pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: top_shadow };
        let size = (self.m.w as f32, self.m.h as f32);
        let first = self.bar.is_empty();
        let unseen = std::mem::take(&mut self.unseen);

        let mut old = std::mem::take(&mut self.bar);
        for (k, r) in &places {
            let what = match *k {
                BarKey::TopBar => What::TopBar,
                BarKey::Island(i) => panel.as_ref().map(|p| &p.what).filter(|_| grown.is_some_and(|(owner, _)| owner == i)).cloned().unwrap_or(What::Island(i)),
            };
            match old.iter().position(|b| b.0 == *k) {
                Some(idx) => {
                    let (_, mut s) = old.remove(idx);
                    let held = matches!((shown.held, *k), (Some((i, _)), BarKey::Island(j)) if i == j);
                    let opens = matches!(s.what, What::Island(_)) && !matches!(what, What::Island(_) | What::TopBar);
                    // Growing swings a little, going back does not.
                    let spring = match panel {
                        _ if held || unseen => None,
                        None if r.w <= s.rect.w && r.h <= s.rect.h => motion.retreat(),
                        _ => motion.panel(),
                    };
                    let use_cx = if *k == BarKey::TopBar { &top_cx } else { &cx };
                    s.update(use_cx, &what, *r, dirty, spring)?;
                    if *k == BarKey::TopBar {
                        if self.bar_pal != Some(top_pal) {
                            s.redo(&top_cx, &self.style)?;
                            self.bar_pal = Some(top_pal);
                            self.bar_shadow = top_shadow;
                        } else if self.bar_shadow != top_shadow {
                            s.page.set_shadow(top_shadow, self.scale)?;
                            self.bar_shadow = top_shadow;
                        }
                    }
                    if opens || held {
                        s.glass.lift(0.0, motion.feedback())?;
                        // Panels lie above the other islands.
                        if let Some((_, c)) = self.carriers.iter().find(|c| c.0 == *k) {
                            self.bars.Children()?.Remove(&c.visual)?;
                            self.bars.Children()?.InsertAtTop(&c.visual)?;
                        }
                    }
                    if *k == BarKey::Island(Island::Apps) {
                        s.page.turn(&cx, panel.as_ref().is_some_and(|p| p.what == What::Start))?;
                    }
                    self.bar.push((*k, s));
                }
                None => {
                    let use_cx = if *k == BarKey::TopBar { &top_cx } else { &cx };
                    let s = Surface::new(use_cx, &self.style, size, &what, *r, edge_of(*k))?;
                    if *k == BarKey::TopBar {
                        let _ = s.glass.match_color(self.bar_color.filter(|_| st.cfg.bar.match_window), Duration::ZERO);
                        self.bar_pal = Some(top_pal);
                        self.bar_shadow = top_shadow;
                    }
                    let c = Carrier::new(&self.gfx, &s.glass)?;
                    self.bars.Children()?.InsertAtTop(&c.visual)?;
                    if first || !self.shows(st, *k) {
                        c.stow()?;
                        s.glass.show()?;
                    } else {
                        s.glass.pop_in(px(*r, self.scale).center_point(), motion.popover())?;
                    }
                    self.carriers.push((*k, c));
                    self.bar.push((*k, s));
                }
            }
        }
        for (k, s) in old {
            if k == BarKey::TopBar {
                self.bar_pal = None;
                self.bar_shadow = false;
            }
            s.glass.pop_out(motion.popover())?;
            let c = self.carriers.iter().position(|c| c.0 == k).map(|idx| self.carriers.remove(idx).1);
            self.leaving.push((s, c));
        }

        if first {
            self.carry(st, motion, None, |k| self.shows(st, k).then_some(true));
        }
        let cx = Cx { gfx: &self.gfx, st, pal: st.pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: false };

        // What floats: at most one popover, one sheet, one menu, one tooltip.
        let floating = |p: &Option<Panel>, sheet: bool| p.clone().filter(|p| grown.is_none() && in_the_middle(&p.what) == sheet);
        let apps = places.iter().find(|i| i.0 == BarKey::Island(Island::Apps) && st.cfg.bar.magnify).map(|i| i.1);
        let edge_for = |p: &Panel| -> Edge {
            if !st.cfg.bar.bar_mode {
                return st.cfg.bar.edge;
            }
            match &p.what {
                What::Tip(_) => {
                    if apps.is_some_and(|a| a.contains(p.from.cx(), p.from.cy())) || p.from.cy() > cx.ctx.h / 2.0 {
                        Edge::Bottom
                    } else {
                        Edge::Top
                    }
                }
                w => layout::panel_edge(st, w),
            }
        };
        let anchor_of = |p: &Panel| if edge_for(p) == Edge::Bottom { (0.5, 1.0) } else { (0.5, 0.0) };
        let rect_of = |p: &Panel| {
            let s = views::size(st, &sh, cx.ctx, &p.what);
            let e = edge_for(p);
            match &p.what {
                w if in_the_middle(w) => layout::middle(cx.ctx, s),
                What::Menu(_) => layout::at(st, cx.ctx, p.from.x, p.from.y, s),
                // Magnified apps reach above the bar.
                What::Tip(_) => layout::above_edge(st, cx.ctx, p.from, s, if apps.is_some_and(|a| a.contains(p.from.cx(), p.from.cy())) { 19.0 } else { 9.0 }, e),
                w if (st.cfg.bar.floating_panels || st.cfg.bar.bar_mode) && panel_owner(w).is_some() => layout::popover_on(st, cx.ctx, p.from, s, e),
                _ => layout::above_edge(st, cx.ctx, p.from, s, if st.cfg.bar.bar_mode && e == Edge::Bottom && st.cfg.bar.magnify { 16.0 } else { 10.0 }, e),
            }
        };
        let pop_want = floating(&panel, false);
        let pop_anchor = pop_want.as_ref().map_or((0.5, 1.0), anchor_of);
        let tip_anchor = tip.as_ref().map_or((0.5, 1.0), anchor_of);
        let slots = [(&mut self.pop, pop_want, pop_anchor), (&mut self.sheet, floating(&panel, true), (0.5, 0.5)), (&mut self.menu, menu, (0.0, 0.0)), (&mut self.tip, tip, tip_anchor)];
        for (slot, want, anchor) in slots {
            if let (Some(s), Some(_)) = (slot.as_ref(), want.as_ref()) {
                if s.glass.anchor() != anchor {
                    let old = slot.take().unwrap();
                    old.glass.pop_out(motion.popover().mul_f32(0.8))?;
                    self.leaving.push((old, None));
                }
            }
            match (slot.as_mut(), want) {
                (Some(s), Some(p)) => {
                    let r = rect_of(&p);
                    let jump = matches!(p.what, What::Menu(_)) && s.what != p.what;
                    // From one app to the next the pointer is waiting for the pictures.
                    let quick = s.what == p.what || matches!((&s.what, &p.what), (What::Windows(_), What::Windows(_)));
                    s.update(&cx, &p.what, r, dirty, if jump { None } else { motion.follow().filter(|_| quick).or(motion.panel()) })?;
                }
                (None, Some(p)) => {
                    let r = rect_of(&p);
                    let s = Surface::new(&cx, &self.style, size, &p.what, r, anchor)?;
                    self.panels.Children()?.InsertAtTop(&s.glass.root)?;
                    let is_bottom = anchor == (0.5, 1.0);
                    let at = match &p.what {
                        What::Menu(_) => (p.from.x, p.from.y),
                        _ if anchor == (0.5, 0.5) => (r.cx(), r.cy()),
                        _ => (p.from.cx(), if is_bottom { r.bottom() } else { r.y }),
                    };
                    let time = if p.what == What::Switcher { motion.popover().mul_f32(0.6) } else { motion.popover() };
                    s.glass.pop_in((at.0 * self.scale, at.1 * self.scale), time)?;
                    *slot = Some(s);
                }
                (Some(_), None) => {
                    let s = slot.take().unwrap();
                    s.glass.pop_out(motion.popover().mul_f32(0.8))?;
                    self.leaving.push((s, None));
                }
                (None, None) => {}
            }
        }
        self.haul(st, motion, shown.cargo.as_ref(), dirty)?;
        if self.cargo.is_none() {
            self.pictures(motion);
        }
        self.mask(st);
        Ok(())
    }

    /// The picture of a carried window, if any of it is on this screen.
    fn card(&self, c: &Cargo) -> Option<Rect> {
        let (x, y) = self.point(c.at.0 - self.m.x, c.at.1 - self.m.y);
        let (w, h) = views::widgets::PREVIEW;
        let r = rect(x - c.grip.0, y - c.grip.1, w, h);
        (r.right() > 0.0 && r.x < self.ctx.w && r.bottom() > 0.0 && r.y < self.ctx.h).then_some(r)
    }
    pub fn concerns(&self, c: &Cargo) -> bool {
        c.to.is_some_and(|l| l.monitor == self.m.id) || self.card(c).is_some()
    }
    /// The pointer moves with a window, or without one again. Screens next to each other each show
    /// their part of the picture.
    pub fn haul(&mut self, st: &State, motion: Motion, cargo: Option<&Cargo>, dirty: u32) -> Result<()> {
        if cargo.is_none() && self.cargo.is_none() && self.target.is_none() {
            return Ok(());
        }
        let cx = Cx { gfx: &self.gfx, st, pal: st.pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: false };
        let size = (self.m.w as f32, self.m.h as f32);
        let card = cargo.and_then(|c| Some((What::Carried(c.win), self.card(c)?)));
        match (self.cargo.as_mut(), &card) {
            (Some(s), Some((what, r))) => s.update(&cx, what, *r, dirty, None)?,
            (None, Some((what, r))) => {
                // At once: it takes the place of what the pointer was on.
                let s = Surface::new(&cx, &self.style, size, what, *r, (0.0, 0.0))?;
                self.panels.Children()?.InsertAtTop(&s.glass.root)?;
                s.glass.show()?;
                self.cargo = Some(s);
            }
            (Some(_), None) => {
                let s = self.cargo.take().unwrap();
                s.glass.pop_out(motion.popover())?;
                self.leaving.push((s, None));
                self.thumbs.clear();
                self.thumbs_for.clear();
            }
            (None, None) => {}
        }
        if self.cargo.is_some() {
            self.thumbs_at = None;
            self.thumbs_for.clear();
            let list = self.wanted_pictures();
            self.thumbs.show(&list, 9.0 * self.scale);
        }

        let k = self.scale;
        let to = cargo.and_then(|c| c.to).filter(|l| l.monitor == self.m.id).map(|l| l.seen.offset(-self.m.x as f32, -self.m.y as f32).inset(3.0 * k, 3.0 * k));
        match (to, &self.target) {
            (Some(to), t) => {
                if t.is_none() {
                    let accent = st.pal.accent;
                    let f = [Frame::new(&self.gfx, size, (2.0 * k).round(), accent)?, Frame::new(&self.gfx, size, 0.0, accent.alpha(0.12))?];
                    for f in &f {
                        self.panels.Children()?.InsertAtBottom(&f.visual)?;
                    }
                    self.target = Some(f);
                }
                for f in self.target.iter().flatten() {
                    // It opens out of the picture.
                    if let (None, Some((_, r))) = (f.at(), &card) {
                        f.go(px(*r, k), 15.0 * k, None, motion.popover())?;
                    }
                    f.go(to, 11.0 * k, motion.follow(), motion.popover())?;
                }
            }
            (None, Some(t)) => {
                for f in t {
                    f.hide(motion.popover())?;
                }
            }
            (None, None) => {}
        }
        Ok(())
    }
    /// The open popover and what is between it and the edge, on the desktop.
    pub fn nest(&self, st: &State) -> Option<Rect> {
        let pop = self.pop.as_ref()?;
        let r = pop.rect;
        let r = if layout::panel_edge(st, &pop.what) == Edge::Bottom { rect(r.x, r.y, r.w, self.ctx.h - r.y) } else { rect(r.x, 0.0, r.w, r.bottom()) };
        Some(px(r, self.scale).offset(self.m.x as f32, self.m.y as f32))
    }
    /// Drop the thumbnail composition device after a display or graphics reset and refresh any open preview.
    pub fn recover_thumbs(&mut self) {
        self.thumbs.recover();
        self.thumbs_for.clear();
        let list = self.wanted_pictures();
        if list.is_empty() {
            self.thumbs_at = None;
        } else {
            self.thumbs_for = list;
            self.thumbs_at = Some(Instant::now());
        }
    }
    /// Rebuild thumbnails only when their composition device has been lost.
    pub fn check_thumbs(&mut self) {
        if !self.thumbs.healthy() {
            self.recover_thumbs();
        }
    }
    /// Live pictures of windows belong to the compositor, not to our glass, so they are placed by hand. They
    /// cannot travel with it: they go when it sets out, and come when it is there.
    fn pictures(&mut self, motion: Motion) {
        let list = self.wanted_pictures();
        let now = Instant::now();
        let there = self.pop.as_ref().map_or(Duration::ZERO, |s| s.glass.left(now));
        let delay = if self.sheet.is_some() { motion.content_out() / 2 } else { motion.popover().max(there) };
        match plan_thumbs(&list, self.thumbs.shows(&list), self.thumbs_at, &self.thumbs_for, now, delay) {
            ThumbPlan::Clear => {
                self.thumbs.clear();
                self.thumbs_at = None;
                self.thumbs_for.clear();
            }
            ThumbPlan::Shown => {
                self.thumbs_at = None;
                self.thumbs_for.clear();
            }
            ThumbPlan::Keep => {}
            ThumbPlan::Wait(at) => {
                if !self.thumbs.any(&list) {
                    // The windows of another app, whose panel this was a moment ago.
                    self.thumbs.clear();
                }
                self.thumbs_for = list;
                self.thumbs_at = Some(at);
            }
        }
    }
    fn wanted_pictures(&self) -> Vec<(isize, Rect)> {
        let k = self.scale;
        [&self.sheet, &self.pop, &self.cargo].into_iter().flatten().flat_map(|s| s.page.out.thumbs.iter().map(move |(h, r)| (*h, px(r.offset(s.rect.x, s.rect.y), k)))).collect()
    }

    /// Take clicks exactly where there is glass.
    fn mask(&mut self, st: &State) {
        let k = self.scale;
        let mut v: Vec<_> = vec![];
        if !self.kept_off {
            // A thread at the edge brings the bar back.
            let strip = (2.0 * k).round().max(2.0) as i32;
            if st.cfg.bar.bar_mode {
                if self.side != Side::Here {
                    v.push((0, 0, self.m.w, strip, 0));
                }
                if self.dock_side != Side::Here {
                    if let Some((l, r)) = self.dock_span() {
                        v.push((l, self.m.h - strip, r, self.m.h, 0));
                    }
                }
            } else if self.side != Side::Here {
                let y = if st.cfg.bar.edge == Edge::Bottom { self.m.h - strip } else { 0 };
                v.push((0, y, self.m.w, y + strip, 0));
            }
        }
        let resting: Vec<Rect> = self
            .bar
            .iter()
            .filter(|b| self.shows(st, b.0))
            .filter_map(|b| match (b.0, &b.1.what) {
                (BarKey::Island(i), What::Island(_)) => Some(self.to_the_edge(st, i, b.1.rect)),
                _ => None,
            })
            .collect();
        for r in resting {
            let r = px(r, k);
            v.push((r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32, 0));
        }
        for s in self.bar.iter().filter(|b| self.shows(st, b.0)).map(|b| &b.1).chain([&self.pop, &self.sheet, &self.menu].into_iter().flatten()) {
            let r = px(s.rect, k);
            v.push((r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32, (views::radius(st, &s.what, s.rect.h) * k) as i32));
        }
        if v != self.region {
            let bounds = smooth_core::layout::input_bounds(&v, self.m.w, self.m.h);
            if bounds != self.input_bounds {
                win::place(self.input, self.m.x + bounds.0, self.m.y + bounds.1, bounds.2, bounds.3);
                self.input_bounds = bounds;
            }
            win::region(self.input, (bounds.0, bounds.1), &v);
            self.region = v;
        }
    }

    /// The part between the middle of an island and the edge of the screen. It belongs to the island
    /// too: the edge is easy to hit, and the pointer is there when it has called the bar. The button for the
    /// desktop has all of its corner.
    fn to_the_edge(&self, st: &State, i: Island, r: Rect) -> Rect {
        let corner = i == Island::ShowDesktop && r.right() > self.ctx.w - layout::MARGIN - 1.0;
        let r = if corner { rect(r.x, r.y, self.ctx.w - r.x, r.h) } else { r };
        match st.cfg.bar.island_edge(i) {
            Edge::Bottom => rect(r.x, r.cy(), r.w, self.ctx.h - r.cy()),
            Edge::Top => rect(r.x, 0.0, r.w, r.cy()),
        }
    }

    /// The places whose list changed under its chrome since anyone asked.
    pub fn swapped(&mut self) -> Vec<Slot> {
        let mut out = vec![];
        for (k, s) in &mut self.bar {
            if std::mem::take(&mut s.swapped) {
                out.push(k.slot());
            }
        }
        for (slot, s) in [(Slot::Pop, &mut self.pop), (Slot::Sheet, &mut self.sheet), (Slot::Menu, &mut self.menu)] {
            if let Some(s) = s {
                if std::mem::take(&mut s.swapped) {
                    out.push(slot);
                }
            }
        }
        for s in [&mut self.tip, &mut self.cargo].into_iter().flatten() {
            s.swapped = false;
        }
        out
    }
    pub fn surface(&self, s: Slot) -> Option<&Surface> {
        match s {
            Slot::Menu => self.menu.as_ref(),
            Slot::Sheet => self.sheet.as_ref(),
            Slot::Pop => self.pop.as_ref(),
            Slot::TopBar => self.bar.iter().find(|b| b.0 == BarKey::TopBar).map(|b| &b.1),
            Slot::Bar(i) => self.bar.iter().find(|b| b.0 == BarKey::Island(i)).map(|b| &b.1),
        }
    }
    /// Do something to a surface that may paint.
    pub fn with<R>(&mut self, st: &State, motion: Motion, s: Slot, f: impl FnOnce(&Cx, &mut Surface) -> R) -> Option<R> {
        let (pal, text_shadow) = if s == Slot::TopBar {
            let pal = self.top_bar_pal(st);
            let sh = self.top_bar_shadow(st, &pal);
            (pal, sh)
        } else {
            (st.pal, false)
        };
        let cx = Cx { gfx: &self.gfx, st, pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow };
        let surface = match s {
            Slot::Menu => self.menu.as_mut(),
            Slot::Sheet => self.sheet.as_mut(),
            Slot::Pop => self.pop.as_mut(),
            Slot::TopBar => self.bar.iter_mut().find(|b| b.0 == BarKey::TopBar).map(|b| &mut b.1),
            Slot::Bar(i) => self.bar.iter_mut().find(|b| b.0 == BarKey::Island(i)).map(|b| &mut b.1),
        }?;
        Some(f(&cx, surface))
    }
    /// What is at a point, from the top layer down.
    pub fn hit(&self, st: &State, x: f32, y: f32) -> Option<(Slot, Option<Place>)> {
        let mut slots = vec![Slot::Menu, Slot::Sheet, Slot::Pop];
        // An open panel covers its neighbours.
        let (open, rest): (Vec<_>, Vec<_>) = self.bar.iter().filter(|b| self.shows(st, b.0)).partition(|b| !matches!(b.1.what, What::Island(_) | What::TopBar));
        slots.extend(open.into_iter().chain(rest).map(|b| b.0.slot()));
        slots.into_iter().find_map(|s| {
            let f = self.surface(s)?;
            let below = || {
                let What::Island(i) = f.what else { return None };
                self.to_the_edge(st, i, f.rect).contains(x, y).then(|| ((x - f.rect.x).min(f.rect.w - 1.0), f.rect.h / 2.0))
            };
            let (lx, ly) = f.local(x, y).or_else(below)?;
            let mut hit = f.page.hit(lx, ly);
            if hit.is_none() {
                match f.what {
                    What::TopBar => {
                        if ly < 5.0 {
                            hit = f.page.hit(lx, f.rect.h / 2.0);
                        }
                        if hit.is_none() && lx > f.rect.w - 6.0 {
                            hit = f.page.hit(f.rect.w - 10.0, f.rect.h / 2.0);
                        }
                    }
                    What::Island(Island::Apps) if st.cfg.bar.bar_mode && ly > f.rect.h - 6.0 => {
                        hit = f.page.hit(lx, f.rect.h / 2.0);
                    }
                    _ => {}
                }
            }
            Some((s, hit))
        })
    }
    pub fn spot(&self, s: Slot, p: Place) -> Option<(&Spot, Rect)> {
        let f = self.surface(s)?;
        Some((f.page.spot(p)?, f.page.place(p)?.offset(f.rect.x, f.rect.y)))
    }
    pub fn island(&self, i: Island) -> Option<Rect> {
        self.bar.iter().find(|b| b.0 == BarKey::Island(i)).map(|b| b.1.rect).or_else(|| self.top_sections.iter().find(|s| s.0 == i).map(|s| s.1))
    }

    /// The pointer is over the apps, at `x` in units of the interface, or no longer there.
    pub fn magnify(&self, x: Option<f32>, motion: Motion) {
        let _ = match x {
            Some(x) => {
                let left = self.island(Island::Apps).map_or(0.0, |r| r.x);
                self.lens.follow((x - left) * self.scale)
            }
            None => Ok(()),
        }
        .and_then(|_| self.lens.strength(x.is_some() as u8 as f32, motion.popover()));
    }
    pub fn lens_to(&self, x: f32) {
        let left = self.island(Island::Apps).map_or(0.0, |r| r.x);
        let _ = self.lens.follow((x - left) * self.scale);
    }

    pub fn levels(&self, v: &[f32; 5], time: Duration) {
        for (_, s) in &self.bar {
            s.page.levels(v, time);
        }
    }
    pub fn has_wave(&self) -> bool {
        self.bar.iter().any(|b| self.side.shows_key(b.0) && b.1.page.has_wave())
    }

    /// Send islands over the edge (`false`) or bring them back (`true`), in a wave that starts at
    /// `from`, a place along the bar, or ends there. Returns how long the last one is on its way.
    fn carry(&self, st: &State, motion: Motion, from: Option<f32>, which: impl Fn(BarKey) -> Option<bool>) -> Duration {
        let cx = Cx { gfx: &self.gfx, st, pal: st.pal, motion, ctx: self.ctx, scale: self.scale, lens: &self.lens, text_shadow: false };
        let x = from.unwrap_or(self.ctx.w / 2.0);
        // The pill alone comes out from below itself.
        let is_alone = |k: BarKey| self.alone && k == BarKey::Island(Island::Pill);
        let far = |r: Rect, k: BarKey| if is_alone(k) { 0.0 } else { (r.x - x).max(x - r.right()).max(0.0) };
        let list: Vec<_> = self.bar.iter().filter_map(|(k, s)| Some((*k, s, &self.carriers.iter().find(|c| c.0 == *k)?.1, which(*k)?))).collect();
        let (first, last) = list.iter().map(|l| far(l.1.rect, l.0)).fold((f32::MAX, 0.0f32), |a, f| (a.0.min(f), a.1.max(f)));
        let mut longest = Duration::ZERO;
        let out_spring = motion.retreat();
        let out_fade = motion.content_in();
        let out_slide = out_spring.map_or(Duration::ZERO, |s| Duration::from_secs_f32(s.settle(0.02)));
        for (k, s, c, on) in list {
            let f = far(s.rect, k);
            let (away, near, after_in) = match k {
                BarKey::TopBar => (Away { x: 0.0, y: -(views::bar::H + 8.0) * self.scale, scale: 1.0 }, 0.0, Duration::ZERO),
                BarKey::Island(i) => {
                    let dy = if st.cfg.bar.island_edge(i) == Edge::Bottom { 76.0 } else { -76.0 } * self.scale;
                    // Gathered under the pointer, from where they spread out.
                    let pull = if is_alone(k) { 0.0 } else { ((x - s.rect.cx()) * 0.24).clamp(-150.0, 150.0) * self.scale };
                    // What grows from less swings further, so the place of the pointer stands out.
                    let near = (1.0 - f / 600.0).max(0.0);
                    (Away { x: pull, y: dy, scale: 0.66 - 0.36 * near }, near, motion.wave(f - first))
                }
            };
            let _ = if on {
                if k == BarKey::Island(Island::Apps) {
                    let _ = s.page.emerge(&cx, x - s.rect.x, after_in);
                }
                let enter_spring = if k == BarKey::TopBar { motion.retreat() } else { motion.emerge(near) };
                c.enter(away, enter_spring, after_in, motion.content_out())
            } else {
                // Mirror the enter wave in reverse: furthest islands leave first, ending at the pointer.
                let after = if k == BarKey::TopBar { Duration::ZERO } else { motion.wave(last - f) };
                longest = longest.max(after);
                c.leave(away, out_spring, after, out_fade)
            };
        }
        longest + out_fade.max(out_slide)
    }

    /// Step aside, or come back. `from`: where along the bar the pointer is, if it is on this screen.
    pub fn step_aside(&mut self, st: &State, motion: Motion, side: Side, dock_side: Side, from: Option<f32>) {
        let dock_side = if st.cfg.bar.bar_mode { dock_side } else { side };
        let was_side = std::mem::replace(&mut self.side, side);
        let was_dock = std::mem::replace(&mut self.dock_side, dock_side);
        if was_side == side && was_dock == dock_side {
            return;
        }
        if side.shows(Island::Pill) {
            let alone = side == Side::Pill;
            self.unseen |= !was_side.shows(Island::Pill) && self.alone != alone;
            self.alone = alone;
        }
        let shows_for = |s: Side, d: Side, k: BarKey| {
            if st.cfg.bar.bar_mode && k == BarKey::Island(Island::Apps) {
                d == Side::Here
            } else {
                s.shows_key(k)
            }
        };
        let time = self.carry(st, motion, from, |k| {
            let on = shows_for(side, dock_side, k);
            (on != shows_for(was_side, was_dock, k)).then_some(on)
        });
        if self.both_gone() {
            // Gone from the screen altogether, so the system can hand it to the video or the game.
            self.hide_at = Some(Instant::now() + time + Duration::from_millis(60));
            if !self.kept_off {
                win::raise(self.input);
            }
        } else if was_side == Side::Gone && was_dock == Side::Gone {
            self.wake();
        }
        self.mask(st);
    }
    fn wake(&mut self) {
        self.hide_at = None;
        win::visible(self.show, true);
        win::raise(self.show);
        win::raise(self.input);
    }
    /// Leave the edge to what is full screen: neither the pointer nor clicks end up with us there.
    pub fn keep_off(&mut self, st: &State, on: bool) {
        if std::mem::replace(&mut self.kept_off, on) != on {
            self.mask(st);
        }
    }
    /// The pointer touches the edge where the bar is hidden: answer at once.
    pub fn touched(&mut self, st: &State, motion: Motion, x: f32, bottom: bool) {
        let time = motion.bloom();
        let hidden = if st.cfg.bar.bar_mode && bottom { self.dock_side != Side::Here && self.has_dock() } else { self.side != Side::Here };
        if time.is_zero() || !hidden {
            return;
        }
        if self.both_gone() {
            self.wake();
            self.hide_at = Some(Instant::now() + time);
        }
        let _ = self.touch.at(x * self.scale, if bottom { self.m.h as f32 } else { 0.0 }, time);
    }
    /// Would something of this size show here, with the pointer there on the desktop?
    pub fn touches(&self, (w, h): (f32, f32), at: (i32, i32)) -> bool {
        // As it leans, it takes a little more.
        let (x, y, r) = (at.0 - self.m.x, at.1 - self.m.y, (w.max(h) * self.scale) as i32 + 40);
        x > -r && x < self.m.w + r && y > -r && y < self.m.h + r
    }
    /// Something of the stash hangs on the pointer. Screens next to each other show their part of it.
    pub fn hold(&mut self, motion: Motion, b: &Bitmap, size: (f32, f32), at: (i32, i32), lean: f32) -> Result<()> {
        let k = self.scale;
        if self.held.is_none() {
            if !self.touches(size, at) {
                return Ok(());
            }
            let (w, h) = ((size.0 * k).round(), (size.1 * k).round());
            // By its lower part, so that the place it goes to can be seen.
            let v = Held::new(&self.gfx, b, (w, h), (w / 2.0, h * 0.86), k, motion.follow())?;
            self.panels.Children()?.InsertAtTop(&v.root)?;
            self.held = Some(v);
            // Over windows that stay on top as well.
            self.raise();
        }
        let v = self.held.as_ref().unwrap();
        v.at((at.0 - self.m.x) as f32, (at.1 - self.m.y) as f32)?;
        v.lean(lean, motion.swing())
    }
    /// The button is up. What was held goes into the program below, or is gone at once.
    pub fn let_go(&mut self, motion: Motion, gently: bool) {
        let Some(v) = self.held.take() else { return };
        let time = if gently { motion.popover() } else { Duration::ZERO };
        if !time.is_zero() {
            let _ = v.leave(motion.retreat(), time);
        }
        self.fading_drags.push((v.root, Instant::now() + time));
    }
    pub fn end_flight(&mut self) -> bool {
        let Some(v) = self.shot_flight.take() else { return false };
        let _ = self.panels.Children().and_then(|c| c.Remove(&v));
        true
    }
    /// The picture of a screenshot flies from the pointer into the pill. Says when it is there; `None`
    /// if it cannot go.
    pub fn fly(&mut self, st: &State, motion: Motion, f: &Flight) -> Option<Duration> {
        if st.pill() != Pill::Shot {
            return None;
        }
        let (b, at) = (&f.picture, f.at);
        let time = motion.flight();
        if time.is_zero() {
            return None;
        }
        let k = self.scale;
        let (pill, pill_h) = match self.surface(Slot::Bar(Island::Pill)).filter(|s| self.side.shows_key(BarKey::Island(Island::Pill)) && matches!(s.what, What::Island(_))) {
            Some(s) => (s.rect, s.rect.h),
            None if self.side == Side::Here && st.cfg.bar.bar_mode => (self.island(Island::Pill)?, views::bar::H),
            None => return None,
        };
        let to = px(views::bar::shot_place_in(st, pill_h)?.offset(pill.x, pill.y), k);
        // As large as the pointer can hold, and all of it on the screen.
        let w = (f.width * k).min(self.m.w as f32 / 3.0);
        let h = w * to.h / to.w;
        let on = |at: i32, size: f32, all: i32| (at as f32 - size / 2.0).clamp(12.0 * k, (all as f32 - size - 12.0 * k).max(12.0 * k));
        let from = rect(on(at.0 - self.m.x, w, self.m.w), on(at.1 - self.m.y, h, self.m.h), w, h);
        let v = smooth_compose::play::fly(&self.gfx, b, k, from, to, views::bar::SHOT_ROUND * k, f.fresh, time).ok()?;
        self.panels.Children().and_then(|c| c.InsertAtTop(&v)).ok()?;
        self.shot_flight = Some(v);
        Some(time)
    }
    /// Something has landed in an island: it gives way for a moment.
    pub fn land(&self, i: Island, motion: Motion) {
        if let Some(s) = self.surface(Slot::Bar(i)).filter(|_| !motion.reduced && self.side.shows_key(BarKey::Island(i))) {
            let _ = s.glass.press(true, None).and_then(|_| s.glass.press(false, motion.bounce()));
        }
    }
    /// For games: not even the thread at the edge stays.
    pub fn vanish(&self, gone: bool) {
        win::visible(self.input, !gone);
    }

    /// Finish what was scheduled. Returns when to look again.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut soon = |t: Option<Instant>| {
            if let Some(t) = t {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        };
        for s in self.bar.iter_mut().map(|b| &mut b.1).chain([&mut self.pop, &mut self.sheet, &mut self.menu, &mut self.tip, &mut self.cargo].into_iter().flatten()) {
            soon(s.tick(now));
        }
        self.leaving.retain_mut(|(s, c)| {
            let t = s.tick(now);
            soon(t);
            // A surface on its way out lives until its glass is hidden.
            let keep = s.glass.leaving();
            if !keep {
                let _ = match c {
                    Some(c) => self.bars.Children().and_then(|k| k.Remove(&c.visual)),
                    None => self.panels.Children().and_then(|k| k.Remove(&s.glass.root)),
                };
            }
            keep
        });
        if self.thumbs_at.is_some_and(|t| now >= t) {
            self.thumbs_at = None;
            self.thumbs_for.clear();
            let list = self.wanted_pictures();
            self.thumbs.show(&list, 9.0 * self.scale);
        }
        soon(self.thumbs_at);
        let panels = &self.panels;
        self.fading_drags.retain(|(v, t)| {
            if now >= *t {
                let _ = panels.Children().and_then(|c| c.Remove(v));
            }
            now < *t
        });
        soon(self.fading_drags.iter().map(|f| f.1).min());
        if self.hide_at.is_some_and(|t| now >= t) {
            self.hide_at = None;
            win::visible(self.show, false);
        }
        soon(self.hide_at);
        next
    }
    pub fn raise(&self) {
        if !self.both_gone() {
            win::raise(self.show);
            win::raise(self.input);
        } else if !self.kept_off {
            win::raise(self.input);
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.thumbs.clear();
        self.strip = None;
        self.dock_strip = None;
        crate::uia::forget(self.input);
        crate::drop::refuse(self.input);
        win::destroy(self.input);
        win::destroy(self.show);
    }
}

fn resolve_top_bar_bg(bar_mode: bool, match_window: bool, solid: bool, bar_color: Option<Color>, wall_bar_color: Option<Color>) -> Option<Color> {
    if !bar_mode {
        return None;
    }
    if match_window {
        if let Some(bg) = bar_color {
            return Some(bg);
        }
    }
    if !solid {
        return wall_bar_color;
    }
    None
}

fn top_bar_has_shadow(bar_mode: bool, match_window: bool, solid: bool, bar_color: Option<Color>, pal_dark: bool) -> bool {
    bar_mode && pal_dark && !solid && !(match_window && bar_color.is_some())
}

fn span_px(r: Rect, scale: f32, screen_w: i32) -> Option<(i32, i32)> {
    let l = (r.x * scale).round().clamp(0.0, screen_w as f32) as i32;
    let ri = (r.right() * scale).round().clamp(l as f32, screen_w as f32) as i32;
    (ri > l).then_some((l, ri))
}

#[derive(Debug, PartialEq)]
enum ThumbPlan {
    Clear,
    Shown,
    Keep,
    Wait(Instant),
}

/// Decide whether live window previews need a new reveal timer. Repeated refreshes while a popover
/// is still opening must keep the first deadline instead of pushing it forward indefinitely.
fn plan_thumbs(list: &[(isize, Rect)], shown: bool, pending_at: Option<Instant>, pending_for: &[(isize, Rect)], now: Instant, delay: Duration) -> ThumbPlan {
    if list.is_empty() {
        return ThumbPlan::Clear;
    }
    if shown {
        return ThumbPlan::Shown;
    }
    if pending_at.is_some() && pending_for == list {
        return ThumbPlan::Keep;
    }
    ThumbPlan::Wait(now + delay)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refreshes_do_not_starve_pending_window_previews() {
        let t0 = Instant::now();
        let delay = Duration::from_millis(180);
        let a = [(1, rect(10.0, 20.0, 160.0, 90.0))];
        let b = [(2, rect(10.0, 20.0, 160.0, 90.0))];

        assert_eq!(plan_thumbs(&a, false, None, &[], t0, delay), ThumbPlan::Wait(t0 + delay));
        // Another refresh arrives before the reveal deadline: keep the original deadline.
        assert_eq!(plan_thumbs(&a, false, Some(t0 + delay), &a, t0 + Duration::from_millis(80), delay), ThumbPlan::Keep);
        // Once shown on a healthy device, no extra timer is armed.
        assert_eq!(plan_thumbs(&a, true, None, &[], t0 + delay, delay), ThumbPlan::Shown);
        // Switching to another app reschedules for the new target.
        assert_eq!(plan_thumbs(&b, false, Some(t0 + delay), &a, t0 + Duration::from_millis(100), delay), ThumbPlan::Wait(t0 + Duration::from_millis(100) + delay));
        // If the preview device is lost (`shown == false`), a refresh schedules recovery immediately.
        assert_eq!(plan_thumbs(&a, false, None, &[], t0 + Duration::from_secs(5), delay), ThumbPlan::Wait(t0 + Duration::from_secs(5) + delay));
        assert_eq!(plan_thumbs(&[], false, Some(t0 + delay), &a, t0, delay), ThumbPlan::Clear);
    }
    #[test]
    fn floating_panels_leave_their_islands_in_place() {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        let mut st = State::new(Default::default(), look);
        for floating in [false, true, false] {
            st.cfg.bar.floating_panels = floating;
            for what in [What::Start, What::Home, What::Clips, What::Code, What::Shot, What::Update] {
                assert_eq!(grows_from(&st, &what), (!floating).then_some(Island::Pill));
            }
            assert_eq!(grows_from(&st, &What::Quick(Quick::Main)), (!floating).then_some(Island::Status));
            assert_eq!(grows_from(&st, &What::Widget(Island::Github)), None);
        }
        st.cfg.bar.bar_mode = true;
        for what in [What::Start, What::Home, What::Quick(Quick::Main), What::Calendar] {
            assert_eq!(grows_from(&st, &what), None);
        }
    }
    #[test]
    fn the_bar_leaves_only_when_nobody_needs_it() {
        let away = Scene { away: true, ..Default::default() };
        assert_eq!(Side::of(Scene { news: true, middle: true, ..Default::default() }), Side::Here);
        assert_eq!(Side::of(away), Side::Gone);
        assert_eq!(Side::of(Scene { revealed: true, ..away }), Side::Here);
        assert_eq!(Side::of(Scene { used: true, news: true, ..away }), Side::Here);
        assert_eq!(Side::of(Scene { news: true, middle: true, ..away }), Side::Pill);
        assert_eq!(Side::of(Scene { middle: true, ..away }), Side::Panel);
        assert!(Side::Pill.shows(Island::Pill) && !Side::Pill.shows(Island::Apps));
        assert!(Side::Here.shows_key(BarKey::TopBar));
        assert!(!Side::Pill.shows_key(BarKey::TopBar));
        assert!(Side::Pill.shows_key(BarKey::Island(Island::Pill)));
        assert!(!Side::Pill.shows_key(BarKey::Island(Island::Apps)));
    }
    #[test]
    fn dock_reveal_span_matches_dock_bounds() {
        assert_eq!(span_px(rect(400.0, 1022.0, 320.0, 52.0), 1.5, 2880), Some((600, 1080)));
        assert_eq!(span_px(rect(-10.0, 1022.0, 2000.0, 52.0), 1.0, 1920), Some((0, 1920)));
        assert_eq!(span_px(rect(500.0, 1022.0, 0.0, 52.0), 1.0, 1920), None);
    }
    #[test]
    fn resolve_top_bar_bg_prefers_window_then_wallpaper() {
        let win = smooth_core::color::rgb(0x202020);
        let wall = smooth_core::color::rgb(0xf0f0f0);
        assert_eq!(resolve_top_bar_bg(false, true, false, Some(win), Some(wall)), None);
        assert_eq!(resolve_top_bar_bg(true, true, false, Some(win), Some(wall)), Some(win));
        assert_eq!(resolve_top_bar_bg(true, true, true, Some(win), Some(wall)), Some(win));
        assert_eq!(resolve_top_bar_bg(true, false, false, Some(win), Some(wall)), Some(wall));
        assert_eq!(resolve_top_bar_bg(true, true, false, None, Some(wall)), Some(wall));
        assert_eq!(resolve_top_bar_bg(true, true, true, None, Some(wall)), None);
        assert_eq!(resolve_top_bar_bg(true, false, true, Some(win), Some(wall)), None);
    }
    #[test]
    fn top_bar_has_shadow_only_for_light_text_over_wallpaper() {
        let win = smooth_core::color::rgb(0x1e1e1e);
        assert!(top_bar_has_shadow(true, true, false, None, true));
        assert!(!top_bar_has_shadow(true, true, false, None, false));
        assert!(!top_bar_has_shadow(true, true, false, Some(win), true));
        assert!(!top_bar_has_shadow(true, true, true, None, true));
        assert!(!top_bar_has_shadow(false, true, false, None, true));
        assert!(top_bar_has_shadow(true, false, false, Some(win), true));
    }
}
