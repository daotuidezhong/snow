//! Visitors on the snow: penguins and snowplows (and the snowmen penguins
//! build). Pure simulation, no platform code.
//!
//! - A penguin keeps one heading for its whole visit: in from one side, out at
//!   the other. At a window's edge (or where another window covers the way) it
//!   hops down and carries on. It hops over a plow coming the other way, and a
//!   plow catching up from behind slows down behind it.
//! - Taskbar visitors walk or drive in from the screen edge; window visitors
//!   float down by parachute. When the window they are on closes or is
//!   minimized, they open a parachute and drift down off the bottom.
//! - With enough snow, a penguin may stop and build a snowman out of it.

use crate::art::sprite;
use crate::pile::{clump_area, Pile, Puff};
use crate::snow::Rng;

/// Rendered penguin height in logical pixels.
const PENGUIN_H: f32 = 24.0;
/// The penguin fills this many of its 128-px atlas cell vertically.
const PENGUIN_CELL_FILL: f32 = 105.0;
/// Rendered snowplow length (exhaust to blade tip) in logical pixels.
const PLOW_LEN: f32 = 44.0;
/// The plow fills this many of its 128-px atlas cell horizontally.
const PLOW_CELL_FILL: f32 = 110.0;
/// Rope length from canopy to load, as a multiple of the load's height.
const ROPE: f32 = 1.6;
/// Snowman ball radii (logical px): base, middle, head.
const BALLS: [f32; 3] = [6.5, 4.8, 3.5];
const MAX_SNOWMEN: usize = 4;

/// One sprite to draw. `half` is half the quad size in px; `sx` < 0 mirrors.
#[derive(Clone, Copy, Debug)]
pub struct Sprite {
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub half: f32,
    pub angle: f32,
    pub sx: f32,
    pub alpha: f32,
    pub tint: [f32; 3],
}

const WHITE: [f32; 3] = [1.0, 1.0, 1.0];

/// Hanging under a parachute. The canopy is at (cx, cy); the load swings below it.
#[derive(Clone, Copy, Debug)]
struct Chute {
    cx: f32,
    cy: f32,
    t: f32,
    phase: f32,
    /// Arriving: the pile it is aiming for. Leaving: None (drifts off the bottom).
    target: Option<u64>,
}

impl Chute {
    fn swing(&self) -> f32 {
        0.32 * (self.t * 1.7 + self.phase).sin()
    }
    /// Where the load's ground point (feet / wheels) is.
    fn load(&self, height: f32) -> (f32, f32) {
        let a = self.swing();
        let l = ROPE * height + height;
        (self.cx - a.sin() * l, self.cy + a.cos() * l)
    }
    /// Drift down, swaying. Returns the load point before and after.
    fn step(&mut self, dt: f32, s: f32, height: f32) -> ((f32, f32), (f32, f32)) {
        let before = self.load(height);
        self.t += dt;
        self.cy += 55.0 * s * dt;
        self.cx += 14.0 * s * (self.t * 0.9 + self.phase).cos() * dt;
        (before, self.load(height))
    }
}

/// A parachute let go after landing: floats up and away, fading.
#[derive(Clone, Copy)]
struct LooseChute {
    x: f32,
    y: f32,
    vx: f32,
    angle: f32,
    age: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PState {
    Walk,
    Idle,
    Slide,
    /// Hopping or tumbling through the air (lands on whatever it meets).
    Air,
    Build,
    Chute,
}

pub struct Penguin {
    pub x: f32,
    /// Feet position (bottom of the penguin).
    pub y: f32,
    vx: f32,
    vy: f32,
    /// Heading for the whole visit: +1 right, -1 left.
    dir: f32,
    speed: f32,
    state: PState,
    timer: f32,
    phase: f32,
    /// Pile it stands on (by id), and that pile's left edge last frame (to ride
    /// along when the window is moved).
    on: Option<u64>,
    on_x0: f32,
    scarf: [f32; 3],
    chute: Option<Chute>,
    /// Snowman being built (index into `snowmen` by id).
    building: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PlowState {
    Drive,
    Chute,
}

pub struct Plow {
    pub x: f32,
    /// Ground point under the plow's centre.
    pub y: f32,
    dir: f32,
    pile: Option<u64>,
    pile_x0: f32,
    front: f32,
    wheel: f32,
    smoke_t: f32,
    state: PlowState,
    chute: Option<Chute>,
    /// Drives on a window (falls off its end by parachute) rather than the taskbar.
    on_window: bool,
    pub done: bool,
}

pub struct Snowman {
    id: u64,
    pile: u64,
    pile_x0: f32,
    pub x: f32,
    y: f32,
    /// 0..1 while being built.
    pub progress: f32,
    /// Which way the carrot points.
    face: f32,
    /// Snow still to scoop up from around it (area, px²).
    owed: f32,
}

/// A puff of exhaust: rises, spreads, fades.
#[derive(Clone, Copy)]
struct Smoke {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    r: f32,
    age: f32,
}

pub struct Visitors {
    pub penguins: Vec<Penguin>,
    pub plows: Vec<Plow>,
    pub snowmen: Vec<Snowman>,
    smoke: Vec<Smoke>,
    loose: Vec<LooseChute>,
    pub penguins_on: bool,
    pub plows_on: bool,
    next_penguin: f32,
    next_plow: f32,
    want_penguin: bool,
    want_plow: bool,
    next_id: u64,
    time: f32,
}

const SCARVES: [[f32; 3]; 5] =
    [[0.86, 0.16, 0.18], [0.16, 0.45, 0.85], [0.1, 0.62, 0.35], [0.98, 0.72, 0.1], [0.62, 0.25, 0.75]];

/// Index of the "floor": the lowest wide pile (normally the taskbar).
fn floor_index(piles: &[Pile], width: f32) -> Option<usize> {
    piles
        .iter()
        .enumerate()
        .filter(|(_, p)| p.x1 - p.x0 >= width * 0.5)
        .max_by(|a, b| a.1.y.total_cmp(&b.1.y))
        .map(|(i, _)| i)
}

fn surface_at(p: &Pile, x: f32) -> f32 {
    match p.cell_at(x) {
        Some(i) => p.y - p.h[i],
        None => p.y,
    }
}

fn pick<T: Copy>(rng: &mut Rng, v: &[T]) -> T {
    v[((rng.f() * v.len() as f32) as usize).min(v.len() - 1)]
}

/// The visible stretch of `p` containing `x`, if any.
fn span_at(p: &Pile, x: f32) -> Option<(f32, f32)> {
    p.visible.iter().copied().find(|&(a, b)| x >= a && x < b)
}

fn penguin_quad(s: f32) -> f32 {
    PENGUIN_H * s * 128.0 / PENGUIN_CELL_FILL
}

fn plow_quad(s: f32) -> f32 {
    PLOW_LEN * s * 128.0 / PLOW_CELL_FILL
}

fn plow_height(s: f32) -> f32 {
    (112.0 - 12.0) / 128.0 * plow_quad(s)
}

/// Distance from the plow's centre to its blade tip.
fn blade_offset(s: f32) -> f32 {
    (124.0 - 64.0) / 128.0 * plow_quad(s)
}

impl Default for Visitors {
    fn default() -> Self {
        Self::new()
    }
}

impl Visitors {
    pub fn new() -> Self {
        Self {
            penguins: Vec::new(),
            plows: Vec::new(),
            snowmen: Vec::new(),
            smoke: Vec::new(),
            loose: Vec::new(),
            penguins_on: true,
            plows_on: true,
            next_penguin: 20.0,
            next_plow: 45.0,
            want_penguin: false,
            want_plow: false,
            next_id: 1,
            time: 0.0,
        }
    }

    pub fn summon_penguin(&mut self) {
        self.want_penguin = true;
    }

    pub fn summon_plow(&mut self) {
        self.want_plow = true;
    }

    /// Window piles with a visible stretch at least `min` px wide.
    fn window_spots(piles: &[Pile], floor: Option<usize>, min: f32) -> Vec<(usize, f32, f32)> {
        let mut out = Vec::new();
        for (i, p) in piles.iter().enumerate() {
            if Some(i) == floor {
                continue;
            }
            for &(a, b) in &p.visible {
                if b - a >= min {
                    out.push((i, a, b));
                }
            }
        }
        out
    }

    /// Rowing with its flippers: while the slide has time left and it has slowed.
    fn paddling(pg: &Penguin, s: f32) -> bool {
        pg.timer > 1.0 && pg.vx.abs() < 65.0 * s
    }

    fn spawn_penguin(&mut self, piles: &[Pile], rng: &mut Rng, s: f32, width: f32, summoned: bool) -> bool {
        let floor = floor_index(piles, width);
        let spots = Self::window_spots(piles, floor, 140.0 * s);
        let dir = if rng.f() < 0.5 { 1.0 } else { -1.0 };
        // Open windows are the fun place to be: most visitors go there when they can.
        let use_window = !spots.is_empty() && (floor.is_none() || rng.f() < if summoned { 0.8 } else { 0.65 });
        let quad = penguin_quad(s);
        let mut pg = Penguin {
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            dir,
            speed: 22.0 * s * rng.range(0.85, 1.15),
            state: PState::Walk,
            timer: rng.range(4.0, 9.0),
            phase: 0.0,
            on: None,
            on_x0: 0.0,
            scarf: pick(rng, &SCARVES),
            chute: None,
            building: None,
        };
        if use_window {
            // Floats down onto the window, near the end it will walk away from.
            let (i, a, b) = pick(rng, &spots);
            let land = if dir > 0.0 { a + (b - a) * rng.range(0.1, 0.4) } else { b - (b - a) * rng.range(0.1, 0.4) };
            let c = Chute { cx: land, cy: -ROPE * quad - quad - 10.0 * s, t: 0.0, phase: rng.range(0.0, 6.28), target: Some(piles[i].id) };
            pg.chute = Some(c);
            pg.state = PState::Chute;
            let (x, y) = c.load(PENGUIN_H * s);
            pg.x = x;
            pg.y = y;
        } else if let Some(i) = floor {
            let p = &piles[i];
            pg.x = if dir > 0.0 { p.x0 - 20.0 * s } else { p.x1 + 20.0 * s };
            pg.y = p.y;
            pg.on = Some(p.id);
            pg.on_x0 = p.x0;
        } else {
            return false;
        }
        self.penguins.push(pg);
        true
    }

    fn spawn_plow(&mut self, piles: &[Pile], rng: &mut Rng, s: f32, width: f32, force: bool) -> bool {
        let floor = floor_index(piles, width);
        let worth = |p: &Pile| force || p.amount() > 0.25 * (p.x1 - p.x0) * p.max_h * 0.5;
        let dir = if rng.f() < 0.5 { 1.0 } else { -1.0 };
        let half = plow_quad(s) / 2.0;
        // Windows with a long, snowy visible stretch can get a plow too.
        let spots: Vec<(usize, f32, f32)> =
            Self::window_spots(piles, floor, 220.0 * s).into_iter().filter(|&(i, _, _)| worth(&piles[i])).collect();
        let floor_ok = floor.is_some_and(|i| worth(&piles[i]));
        let use_window = !spots.is_empty() && (!floor_ok || rng.f() < if force { 0.8 } else { 0.5 });
        if use_window {
            let (i, a, b) = pick(rng, &spots);
            let land = if dir > 0.0 { a + half } else { b - half };
            let c = Chute { cx: land, cy: -ROPE * 40.0 * s - 60.0 * s, t: 0.0, phase: rng.range(0.0, 6.28), target: Some(piles[i].id) };
            let (x, y) = c.load(plow_height(s));
            self.plows.push(Plow {
                x,
                y,
                dir,
                pile: None,
                pile_x0: 0.0,
                front: x,
                wheel: 0.0,
                smoke_t: 0.0,
                state: PlowState::Chute,
                chute: Some(c),
                on_window: true,
                done: false,
            });
            return true;
        }
        let Some(i) = floor.filter(|_| floor_ok) else { return false };
        let p = &piles[i];
        let x = if dir > 0.0 { p.x0 - half * 2.0 } else { p.x1 + half * 2.0 };
        self.plows.push(Plow {
            x,
            y: p.y,
            dir,
            pile: Some(p.id),
            pile_x0: p.x0,
            front: x + dir * blade_offset(s),
            wheel: 0.0,
            smoke_t: 0.0,
            state: PlowState::Drive,
            chute: None,
            on_window: false,
            done: false,
        });
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, dt: f32, piles: &mut [Pile], puffs: &mut Vec<Puff>, rng: &mut Rng, scale: f32, width: f32, height: f32) {
        self.time += dt;
        let s = scale;

        // Arrivals.
        self.next_penguin -= dt;
        if self.want_penguin || (self.penguins_on && self.next_penguin <= 0.0 && self.penguins.len() < 4) {
            let summoned = self.want_penguin;
            if self.spawn_penguin(piles, rng, s, width, summoned) {
                self.want_penguin = false;
            }
            self.next_penguin = rng.range(35.0, 80.0);
        }
        self.next_plow -= dt;
        if self.want_plow || (self.plows_on && self.next_plow <= 0.0 && self.plows.is_empty()) {
            let forced = self.want_plow;
            if self.spawn_plow(piles, rng, s, width, forced) {
                self.want_plow = false;
                self.next_plow = rng.range(70.0, 140.0);
            } else {
                self.next_plow = 10.0;
            }
        }

        for p in piles.iter_mut() {
            p.boost = None;
            p.wall = None;
        }
        self.step_snowmen(dt, piles, puffs, rng, s);
        self.step_plows(dt, piles, puffs, rng, s, height);
        self.step_penguins(dt, piles, puffs, rng, s, width, height);

        for m in &mut self.smoke {
            m.age += dt;
            m.x += m.vx * dt;
            m.y += m.vy * dt;
            m.vy *= (-0.8 * dt).exp();
            m.r += 5.0 * s * dt;
        }
        self.smoke.retain(|m| m.age < 1.4);
        for c in &mut self.loose {
            c.age += dt;
            c.x += c.vx * dt;
            c.y -= 25.0 * s * dt;
            c.angle += 0.4 * dt;
        }
        self.loose.retain(|c| c.age < 2.5);
    }

    fn break_snowman(sm: &Snowman, push: f32, puffs: &mut Vec<Puff>, rng: &mut Rng, s: f32) {
        let mut y = sm.y;
        for (k, r) in BALLS.iter().enumerate() {
            let r = r * s * sm.progress.min(1.0);
            y -= r * if k == 0 { 1.0 } else { 1.8 };
            let n = 3 + (r / s) as usize;
            for _ in 0..n {
                let a = std::f32::consts::PI * (r * 0.5).powi(2);
                let v = (push * rng.range(60.0, 160.0) * s + rng.range(-50.0, 50.0) * s, -rng.range(60.0, 200.0) * s);
                let (cx, cy) = (sm.x + rng.range(-r, r), y + rng.range(-r, r));
                puffs.push(clump(rng, cx, cy, v, a.max(4.0 * s * s)));
            }
        }
    }

    fn step_snowmen(&mut self, dt: f32, piles: &mut [Pile], puffs: &mut Vec<Puff>, rng: &mut Rng, s: f32) {
        let mut i = 0;
        while i < self.snowmen.len() {
            let sm = &mut self.snowmen[i];
            let Some(p) = piles.iter_mut().find(|p| p.id == sm.pile) else {
                // Its window went away: it tumbles down in pieces.
                let sm = self.snowmen.swap_remove(i);
                Self::break_snowman(&sm, 0.0, puffs, rng, s);
                continue;
            };
            sm.x += p.x0 - sm.pile_x0;
            sm.pile_x0 = p.x0;
            // Scoop up the snow it is made of from around its base.
            if sm.owed > 0.0 {
                let take = (sm.owed).min(80.0 * s * s * dt * 4.0);
                sm.owed -= take;
                let r = 22.0 * s;
                let cells: Vec<usize> = (0..p.h.len()).filter(|&c| (p.cell_x(c) - sm.x).abs() <= r && p.h[c] > 0.5).collect();
                if !cells.is_empty() {
                    let per = take / p.cell / cells.len() as f32;
                    for c in cells {
                        p.h[c] = (p.h[c] - per).max(0.3);
                    }
                }
            }
            sm.y = surface_at(p, sm.x);
            i += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_plows(&mut self, dt: f32, piles: &mut [Pile], puffs: &mut Vec<Puff>, rng: &mut Rng, s: f32, height: f32) {
        let quad = plow_quad(s);
        let blade = blade_offset(s);
        let ph = plow_height(s);
        // Penguins on each pile: (pile, x, dir, moving speed, walking?)
        let pens: Vec<(Option<u64>, f32, f32, f32, bool)> = self
            .penguins
            .iter()
            .map(|p| (p.on, p.x, p.dir, if p.state == PState::Walk { p.speed } else { 0.0 }, p.state != PState::Air && p.state != PState::Chute))
            .collect();
        let mut broken: Vec<(u64, f32)> = Vec::new();
        for plow in &mut self.plows {
            match plow.state {
                PlowState::Chute => {
                    let mut c = plow.chute.unwrap();
                    let (before, after) = c.step(dt, s, ph);
                    plow.x = after.0;
                    plow.y = after.1;
                    if let Some(t) = c.target {
                        if let Some(p) = piles.iter().find(|p| p.id == t) {
                            if span_at(p, after.0).is_some() {
                                let top = p.y;
                                if before.1 <= top && after.1 >= top {
                                    // Touch down; the chute is let go and floats away.
                                    plow.y = top;
                                    plow.pile = Some(t);
                                    plow.pile_x0 = p.x0;
                                    plow.front = plow.x + plow.dir * blade;
                                    plow.state = PlowState::Drive;
                                    plow.chute = None;
                                    self.loose.push(LooseChute { x: c.cx, y: c.cy, vx: plow.dir * 12.0 * s, angle: 0.0, age: 0.0 });
                                    continue;
                                }
                            }
                        } else {
                            c.target = None;
                        }
                    }
                    plow.chute = Some(c);
                    if plow.y - ph > height + 20.0 * s {
                        plow.done = true;
                    }
                }
                PlowState::Drive => {
                    let Some(p) = plow.pile.and_then(|id| piles.iter_mut().find(|p| p.id == id)) else {
                        // Its window closed under it: out comes the parachute.
                        plow.state = PlowState::Chute;
                        plow.chute = Some(Chute { cx: plow.x, cy: plow.y - ph - ROPE * ph, t: 0.0, phase: rng.range(0.0, 6.28), target: None });
                        plow.pile = None;
                        continue;
                    };
                    // Ride along if the window was moved.
                    let shift = p.x0 - plow.pile_x0;
                    plow.x += shift;
                    plow.front += shift;
                    plow.pile_x0 = p.x0;
                    plow.y = p.y;
                    // Slow down behind a penguin walking the same way, wait for one
                    // that has stopped with its back to us; one facing us hops over.
                    let mut speed = 48.0 * s;
                    for &(on, px, pdir, pspeed, grounded) in &pens {
                        if on != plow.pile || !grounded {
                            continue;
                        }
                        let gap = (px - plow.front) * plow.dir;
                        if gap > 0.0 && gap < 16.0 * s && pdir == plow.dir {
                            speed = speed.min(pspeed * 0.95);
                        }
                    }
                    plow.x += plow.dir * speed * dt;
                    let front = plow.x + plow.dir * blade;
                    let back = plow.front - plow.dir * 3.0 * p.cell;
                    // The end of the road: the pile's end, or (on a window) where the
                    // visible stretch runs out under another window.
                    let road_end = if plow.on_window {
                        match span_at(p, plow.x) {
                            Some((a, b)) => if plow.dir > 0.0 { b } else { a },
                            None => plow.x,
                        }
                    } else if plow.dir > 0.0 {
                        p.x1
                    } else {
                        p.x0
                    };
                    let lost = p.plow_push(back, front);
                    plow.front = front;
                    for sm in self.snowmen.iter().filter(|sm| Some(sm.pile) == plow.pile) {
                        let d = (sm.x - front) * plow.dir;
                        if (-4.0 * s..=0.0).contains(&d) {
                            broken.push((sm.id, plow.dir));
                        }
                    }
                    if front >= p.x0 && front < p.x1 {
                        p.wall = p.cell_at(front);
                    }
                    if let Some(i) = p.cell_at(front.clamp(p.x0, p.x1 - 0.01)) {
                        let n = p.h.len();
                        let reach = (30.0 * s / p.cell) as usize;
                        p.boost = Some(if plow.dir > 0.0 { (i, (i + reach).min(n - 1)) } else { (i.saturating_sub(reach), i) });
                    }
                    let mut off = lost;
                    while off > 2.0 * s * s {
                        let a = clump_area(rng, s).min(off);
                        off -= a;
                        let x = if plow.dir > 0.0 { p.x1 } else { p.x0 };
                        let y = p.y - rng.range(2.0, 8.0) * s;
                        let v = (plow.dir * rng.range(40.0, 110.0) * s, rng.range(-60.0, 10.0) * s);
                        puffs.push(clump(rng, x, y, v, a));
                    }
                    while p.boost_excess > 1.0 * s * s {
                        let a = clump_area(rng, s).min(p.boost_excess);
                        p.boost_excess -= a;
                        let x = front + plow.dir * rng.range(2.0, 10.0) * s;
                        let y = surface_at(p, x) - rng.range(0.0, 3.0) * s;
                        let v = (plow.dir * rng.range(50.0, 140.0) * s, -rng.range(100.0, 220.0) * s);
                        puffs.push(clump(rng, x, y, v, a));
                    }
                    p.boost_excess = 0.0;
                    plow.wheel += plow.dir * speed * dt / (14.0 / 128.0 * quad);
                    plow.smoke_t -= dt;
                    if plow.smoke_t <= 0.0 {
                        plow.smoke_t = rng.range(0.12, 0.22);
                        let (ex, ey) = cell_point(plow.x, plow.y, plow.dir, quad, 24.5, 13.0);
                        self.smoke.push(Smoke { x: ex, y: ey, vx: -plow.dir * rng.range(4.0, 14.0) * s, vy: -rng.range(20.0, 36.0) * s, r: 1.4 * s, age: 0.0 });
                    }
                    let past = (plow.x - road_end) * plow.dir;
                    if plow.on_window && past > 0.0 {
                        // Drove off the end of the window: chute opens.
                        plow.state = PlowState::Chute;
                        plow.chute = Some(Chute { cx: plow.x, cy: plow.y - ph - ROPE * ph, t: 0.0, phase: rng.range(0.0, 6.28), target: None });
                        plow.pile = None;
                    } else if !plow.on_window && past > quad {
                        plow.done = true;
                    }
                }
            }
        }
        self.plows.retain(|p| !p.done);
        for (id, push) in broken {
            if let Some(i) = self.snowmen.iter().position(|s| s.id == id) {
                let sm = self.snowmen.swap_remove(i);
                Self::break_snowman(&sm, push, puffs, rng, s);
                for pg in &mut self.penguins {
                    if pg.building == Some(id) {
                        pg.building = None;
                        pg.state = PState::Idle;
                        pg.timer = 0.5;
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_penguins(&mut self, dt: f32, piles: &mut [Pile], puffs: &mut Vec<Puff>, rng: &mut Rng, s: f32, width: f32, height: f32) {
        let floor_id = floor_index(piles, width).map(|i| piles[i].id);
        let g = 900.0 * s;
        let ph = PENGUIN_H * s;
        let plows: Vec<(Option<u64>, f32, f32)> =
            self.plows.iter().filter(|p| p.state == PlowState::Drive).map(|p| (p.pile, p.x + p.dir * blade_offset(s), p.dir)).collect();
        let mut new_snowmen: Vec<Snowman> = Vec::new();
        let mut snowmen_count = self.snowmen.len();
        for pg in &mut self.penguins {
            let pile_i = pg.on.and_then(|id| piles.iter().position(|p| p.id == id));
            let grounded = matches!(pg.state, PState::Walk | PState::Idle | PState::Slide | PState::Build);
            if grounded && pile_i.is_none() {
                // The window under it closed or was minimized: parachute!
                pg.state = PState::Chute;
                pg.chute = Some(Chute { cx: pg.x, cy: pg.y - ph - ROPE * ph, t: 0.0, phase: rng.range(0.0, 6.28), target: None });
                pg.on = None;
                pg.building = None;
            }
            if let Some(i) = pile_i {
                // Ride along with a window being moved.
                let p = &piles[i];
                pg.x += p.x0 - pg.on_x0;
                pg.on_x0 = p.x0;
            }
            pg.timer -= dt;
            match pg.state {
                PState::Walk => {
                    let i = pile_i.unwrap();
                    // A plow coming the other way: hop right over it.
                    let mut hop = false;
                    for &(pid, front, pdir) in &plows {
                        let gap = (pg.x - front) * pdir;
                        if pid == pg.on && pdir != pg.dir && gap > 0.0 && gap < 14.0 * s {
                            hop = true;
                        }
                    }
                    if hop {
                        pg.state = PState::Air;
                        pg.vx = pg.dir * pg.speed * 1.4;
                        pg.vy = -330.0 * s;
                        pg.on = None;
                        continue;
                    }
                    let before = pg.phase;
                    pg.phase += dt * 7.0;
                    let nx = pg.x + pg.dir * pg.speed * dt;
                    let p = &mut piles[i];
                    let is_floor = Some(p.id) == floor_id;
                    let blocked = nx < p.x0 || nx >= p.x1 || !p.is_visible(nx);
                    if blocked && is_floor {
                        // Off the end of the taskbar: keep walking off screen.
                        pg.x = nx;
                        pg.y = p.y;
                    } else if blocked {
                        // End of the window, or another window in the way: hop down.
                        pg.state = PState::Air;
                        pg.vx = pg.dir * pg.speed * 1.2;
                        pg.vy = -120.0 * s;
                        pg.on = None;
                        pg.x = nx;
                    } else {
                        pg.x = nx;
                        // A footprint at every step; then stand in it.
                        if (before / std::f32::consts::PI).floor() != (pg.phase / std::f32::consts::PI).floor() {
                            let side = if (pg.phase / std::f32::consts::PI) as i64 % 2 == 0 { 3.0 } else { -3.0 };
                            p.press(pg.x + pg.dir * side * s, 2.5 * s, 0.75);
                        }
                        pg.y = surface_at(p, nx);
                        let depth = p.cell_at(pg.x).map(|c| p.h[c]).unwrap_or(0.0);
                        let away_from_ends = pg.x - p.x0 > 40.0 * s && p.x1 - pg.x > 40.0 * s;
                        let ahead = pg.x + pg.dir * 12.0 * s;
                        let room = p.is_visible(ahead)
                            && self.snowmen.iter().chain(new_snowmen.iter()).all(|sm| sm.pile != p.id || (sm.x - ahead).abs() > 45.0 * s);
                        if depth >= (0.45 * p.max_h).max(5.0 * s) && away_from_ends && room && snowmen_count < MAX_SNOWMEN && rng.f() < dt * 0.08 {
                            // Plenty of snow here: build a snowman.
                            let id = self.next_id;
                            self.next_id += 1;
                            let volume: f32 = BALLS.iter().map(|r| std::f32::consts::PI * (r * s).powi(2)).sum();
                            new_snowmen.push(Snowman {
                                id,
                                pile: p.id,
                                pile_x0: p.x0,
                                x: ahead,
                                y: surface_at(p, ahead),
                                progress: 0.0,
                                face: -pg.dir,
                                owed: volume,
                            });
                            snowmen_count += 1;
                            pg.building = Some(id);
                            pg.state = PState::Build;
                            pg.timer = 7.0;
                        }
                    }
                    if pg.state == PState::Walk && pg.timer <= 0.0 {
                        // Pause now and then; in deep snow, sometimes a belly slide.
                        let depth = p.cell_at(pg.x).map(|c| p.h[c]).unwrap_or(0.0);
                        if depth > 3.0 * s && rng.f() < 0.35 {
                            pg.state = PState::Slide;
                            pg.vx = pg.dir * 70.0 * s;
                            pg.timer = rng.range(3.0, 6.0);
                            pg.phase = 0.0;
                        } else {
                            pg.state = PState::Idle;
                            pg.timer = rng.range(1.0, 3.0);
                        }
                    }
                }
                PState::Build => {
                    pg.phase += dt * 10.0;
                    if let Some(i) = pile_i {
                        pg.y = surface_at(&piles[i], pg.x);
                    }
                    let id = pg.building;
                    let done = pg.timer <= 0.0;
                    if let Some(sm) = self.snowmen.iter_mut().chain(new_snowmen.iter_mut()).find(|sm| Some(sm.id) == id) {
                        sm.progress = (1.0 - pg.timer / 7.0).clamp(0.0, 1.0);
                    }
                    if done || id.is_none() {
                        pg.building = None;
                        // Admire it a moment, or slide off on its belly.
                        if rng.f() < 0.5 {
                            pg.state = PState::Idle;
                            pg.timer = rng.range(2.0, 4.0);
                        } else {
                            pg.state = PState::Slide;
                            pg.vx = pg.dir * 70.0 * s;
                            pg.timer = rng.range(3.0, 6.0);
                            pg.phase = 0.0;
                        }
                    }
                }
                PState::Idle => {
                    pg.phase = 0.0;
                    if let Some(i) = pile_i {
                        pg.y = surface_at(&piles[i], pg.x);
                    }
                    if pg.timer <= 0.0 {
                        pg.state = PState::Walk;
                        pg.timer = rng.range(4.0, 9.0);
                    }
                }
                PState::Slide => {
                    let i = pile_i.unwrap();
                    let p = &mut piles[i];
                    // Tobogganing: glides on its belly, losing speed to friction, and
                    // when it slows it rows with its flippers to keep going.
                    let before = pg.phase.sin();
                    pg.phase += dt * 5.5;
                    pg.vx *= (-0.55 * dt).exp();
                    if Self::paddling(pg, s) && before < 0.0 && pg.phase.sin() >= 0.0 {
                        pg.vx += pg.dir * 24.0 * s;
                    }
                    let nx = pg.x + pg.vx * dt;
                    if nx < p.x0 || nx >= p.x1 || !p.is_visible(nx) {
                        pg.state = PState::Walk;
                        pg.timer = rng.range(4.0, 9.0);
                    } else {
                        // Glides over the snow without digging into it.
                        pg.x = nx;
                        pg.y = surface_at(p, nx);
                        if rng.f() < dt * pg.vx.abs() / s * 0.25 {
                            let v = (-pg.vx * rng.range(0.1, 0.3), -rng.range(15.0, 50.0) * s);
                            puffs.push(powder(rng, pg.x - pg.dir * 7.0 * s, pg.y - 0.5 * s, v, s));
                        }
                    }
                    if pg.state == PState::Slide && pg.timer <= 0.0 && pg.vx.abs() < 25.0 * s {
                        // Gets back up on its feet.
                        pg.state = PState::Idle;
                        pg.timer = rng.range(0.6, 1.2);
                    }
                }
                PState::Air => {
                    let prev = pg.y;
                    pg.vy += g * dt;
                    pg.x += pg.vx * dt;
                    pg.y += pg.vy * dt;
                    if pg.vy > 0.0 {
                        for p in piles.iter_mut() {
                            if pg.x >= p.x0 && pg.x < p.x1 && p.is_visible(pg.x) {
                                let top = surface_at(p, pg.x);
                                if prev <= top && pg.y >= top {
                                    pg.y = top;
                                    pg.on = Some(p.id);
                                    pg.on_x0 = p.x0;
                                    pg.state = PState::Idle;
                                    pg.timer = rng.range(0.5, 1.2);
                                    for _ in 0..6 {
                                        let v = (rng.range(-60.0, 60.0) * s, -rng.range(30.0, 90.0) * s);
                                        puffs.push(powder(rng, pg.x, top, v, s));
                                    }
                                    p.press(pg.x, 5.0 * s, 0.7);
                                    break;
                                }
                            }
                        }
                    }
                }
                PState::Chute => {
                    let mut c = pg.chute.unwrap();
                    let (before, after) = c.step(dt, s, ph);
                    pg.x = after.0;
                    pg.y = after.1;
                    let mut landed = false;
                    if let Some(t) = c.target {
                        if let Some(p) = piles.iter_mut().find(|p| p.id == t) {
                            if p.is_visible(after.0) && after.0 >= p.x0 && after.0 < p.x1 {
                                let top = surface_at(p, after.0);
                                if before.1 <= top && after.1 >= top {
                                    pg.y = top;
                                    pg.on = Some(t);
                                    pg.on_x0 = p.x0;
                                    pg.state = PState::Idle;
                                    pg.timer = rng.range(0.8, 1.5);
                                    p.press(pg.x, 4.0 * s, 0.8);
                                    self.loose.push(LooseChute { x: c.cx, y: c.cy, vx: pg.dir * 10.0 * s, angle: 0.0, age: 0.0 });
                                    landed = true;
                                }
                            }
                        } else {
                            c.target = None;
                        }
                    }
                    pg.chute = if landed { None } else { Some(c) };
                }
            }
        }
        self.snowmen.extend(new_snowmen);
        // Gone once off screen or past the bottom.
        let margin = 60.0 * s;
        self.penguins.retain(|p| p.x > -margin && p.x < width + margin && p.y < height + margin + ph);
    }

    /// Everything to draw, in back-to-front order.
    pub fn sprites(&self, piles: &[Pile], scale: f32, out: &mut Vec<Sprite>) {
        let s = scale;
        let shown = |id: Option<u64>, x: f32| {
            id.and_then(|id| piles.iter().find(|p| p.id == id)).is_none_or(|p| x < p.x0 || x >= p.x1 || p.is_visible(x))
        };
        for m in &self.smoke {
            let a = 0.4 * (1.0 - m.age / 1.4);
            out.push(Sprite { id: sprite::DISC[2], x: m.x, y: m.y, half: m.r / 0.3, angle: 0.0, sx: 1.0, alpha: a, tint: [0.62, 0.64, 0.68] });
        }
        for c in &self.loose {
            let a = 1.0 - c.age / 2.5;
            out.push(Sprite { id: sprite::PARACHUTE, x: c.x, y: c.y, half: canopy_half(PENGUIN_H * s), angle: c.angle, sx: 1.0, alpha: a, tint: WHITE });
        }
        for sm in &self.snowmen {
            if shown(Some(sm.pile), sm.x) {
                snowman_sprites(sm, s, out);
            }
        }
        for plow in &self.plows {
            let mut v = Vec::new();
            plow_sprites(plow, self.time, s, &mut v);
            match (plow.state, plow.chute) {
                (PlowState::Chute, Some(c)) => hang(&c, plow.x, plow.y, plow_height(s), &mut v, out),
                _ if shown(plow.pile, plow.x) => out.extend(v),
                _ => {}
            }
        }
        for pg in &self.penguins {
            let mut v = Vec::new();
            penguin_sprites(pg, s, self.time, &mut v);
            match (pg.state, pg.chute) {
                (PState::Chute, Some(c)) => hang(&c, pg.x, pg.y, PENGUIN_H * s, &mut v, out),
                _ if shown(pg.on, pg.x) => out.extend(v),
                _ => {}
            }
        }
    }
}

/// Canopy quad half-size for a load of `height`: its lines (which meet at the
/// bottom of the sprite, cell y 124, from the hem at cell y 52) span the rope.
fn canopy_half(height: f32) -> f32 {
    ROPE * height * 128.0 / (2.0 * 72.0)
}

/// Draw `load` (laid out upright around its ground point (gx, gy)) hanging under
/// the chute's canopy. The whole rig swings about the canopy by the chute's angle.
fn hang(c: &Chute, gx: f32, gy: f32, height: f32, load: &mut [Sprite], out: &mut Vec<Sprite>) {
    let a = c.swing();
    let (sa, ca) = a.sin_cos();
    // Clockwise rotation in screen space (y down), matching Direct2D's angles.
    let rot = |dx: f32, dy: f32| (dx * ca - dy * sa, dx * sa + dy * ca);
    let l = ROPE * height + height;
    for sp in load.iter_mut() {
        let (rx, ry) = rot(sp.x - gx, l + (sp.y - gy));
        sp.x = c.cx + rx;
        sp.y = c.cy + ry;
        sp.angle += a;
    }
    let half = canopy_half(height);
    let (rx, ry) = rot(0.0, ROPE * height - (124.0 - 64.0) / 128.0 * 2.0 * half);
    out.push(Sprite { id: sprite::PARACHUTE, x: c.cx + rx, y: c.cy + ry, half, angle: a, sx: 1.0, alpha: 1.0, tint: WHITE });
    out.extend_from_slice(load);
}

/// A point given in the plow sprite's cell coordinates (facing right), in world px,
/// for a plow whose ground point is (x, y).
fn cell_point(x: f32, y: f32, dir: f32, quad: f32, cx: f32, cy: f32) -> (f32, f32) {
    let centre_y = y - (112.0 - 64.0) / 128.0 * quad;
    (x + dir * (cx - 64.0) / 128.0 * quad, centre_y + (cy - 64.0) / 128.0 * quad)
}

fn plow_sprites(plow: &Plow, time: f32, s: f32, out: &mut Vec<Sprite>) {
    let quad = plow_quad(s);
    let cy = plow.y - (112.0 - 64.0) / 128.0 * quad;
    out.push(Sprite { id: sprite::PLOW, x: plow.x, y: cy, half: quad / 2.0, angle: 0.0, sx: plow.dir, alpha: 1.0, tint: WHITE });
    let wr = 14.0 / 128.0 * quad;
    for wx in [38.0, 86.0] {
        let (x, y) = cell_point(plow.x, plow.y, plow.dir, quad, wx, 98.0);
        out.push(Sprite { id: sprite::WHEEL, x, y, half: wr * 64.0 / 58.0, angle: plow.wheel, sx: 1.0, alpha: 1.0, tint: WHITE });
    }
    // Two amber beacons, flashing alternately.
    for (k, bx) in [35.0, 51.0].into_iter().enumerate() {
        let blink = ((time * 6.0 + k as f32 * std::f32::consts::PI).sin() * 0.5 + 0.5).powi(3);
        let (x, y) = cell_point(plow.x, plow.y, plow.dir, quad, bx, 30.5);
        out.push(Sprite { id: sprite::DISC[2], x, y, half: 4.0 * s / 0.3, angle: 0.0, sx: 1.0, alpha: 0.25 + 0.6 * blink, tint: [1.0, 0.6, 0.1] });
        out.push(Sprite { id: sprite::DISC[0], x, y, half: 1.3 * s / 0.42, angle: 0.0, sx: 1.0, alpha: 1.0, tint: [1.0, 0.72 + 0.2 * blink, 0.2] });
    }
}

/// Flipper angles (near, far) relative to the body, in radians: 0 hangs down
/// along the body, negative swings forward and up, positive back.
fn flipper_angles(pg: &Penguin, s: f32, time: f32) -> (f32, f32) {
    let seed = (pg.speed * 13.7).fract() * 10.0;
    match pg.state {
        // Swinging with each step, opposite to each other.
        PState::Walk => {
            let sn = pg.phase.sin();
            (0.3 + 0.3 * sn, 0.3 - 0.3 * sn)
        }
        // Standing: arms slightly out, and now and then a happy flap.
        PState::Idle => {
            if ((time * 0.45 + seed).fract()) < 0.12 {
                let f = (time * 15.0).sin().abs();
                (0.2 - 1.0 * f, 0.2 - 0.9 * f)
            } else {
                (0.18, 0.12)
            }
        }
        // Patting the snowman into shape, flippers taking turns, reaching higher
        // as it grows; then slowly placing the eyes, nose and hat.
        PState::Build => {
            let prog = (1.0 - pg.timer / 7.0).clamp(0.0, 1.0);
            if prog < 0.8 {
                let reach = -0.6 - 1.3 * (prog / 0.8);
                (reach + 0.45 * pg.phase.sin(), reach + 0.45 * (pg.phase + std::f32::consts::PI).sin())
            } else {
                (-2.0 + 0.5 * (pg.phase * 0.35).sin(), -0.4)
            }
        }
        // Belly down: flippers trail back along the body, fluttering for balance,
        // or rowing when it slows.
        PState::Slide => {
            if Visitors::paddling(pg, s) {
                let stroke = pg.phase.sin().max(0.0);
                (0.15 - 1.2 * stroke, 0.15 - 1.1 * stroke)
            } else {
                (0.12 + 0.12 * (time * 9.0).sin(), 0.1 + 0.12 * (time * 9.0 + 1.3).sin())
            }
        }
        // In the air: flapping hard.
        PState::Air => {
            let f = (time * 30.0).sin();
            (-1.2 + 0.8 * f, -1.1 + 0.8 * f)
        }
        // Holding on to the parachute lines.
        PState::Chute => (-2.75 + 0.12 * (time * 3.0).sin(), -2.55 + 0.12 * (time * 3.0 + 1.0).sin()),
    }
}

fn penguin_sprites(pg: &Penguin, s: f32, time: f32, out: &mut Vec<Sprite>) {
    let quad = penguin_quad(s);
    let foot = (121.0 - 64.0) / 128.0 * quad;
    let (pose, angle, bob) = match pg.state {
        PState::Walk => {
            let sn = pg.phase.sin();
            let pose = if sn > 0.35 { 1 } else if sn < -0.35 { 2 } else { 0 };
            (pose, 0.12 * sn, -1.1 * s * sn.abs())
        }
        // Leaning in to work on the snowman, shuffling its feet.
        PState::Build => {
            let sn = pg.phase.sin();
            (if sn > 0.0 { 1 } else { 0 }, pg.dir * (0.16 + 0.05 * sn), -0.8 * s * sn.abs())
        }
        // Belly down, head first, rocking gently as it glides.
        PState::Slide => (0, pg.dir * (1.45 + 0.04 * (time * 7.0).sin()), 0.0),
        PState::Air => (1, pg.dir * 0.3, 0.0),
        PState::Chute => (0, 0.0, 0.0),
        PState::Idle => (0, 0.0, 0.0),
    };
    // Rotate about the feet, so the body tips over its feet.
    let (sa, ca) = angle.sin_cos();
    let (cx, cy) = if pg.state == PState::Slide { (pg.x, pg.y - 0.25 * quad) } else { (pg.x + sa * foot, pg.y - ca * foot + bob) };
    let rot = |a: f32, dx: f32, dy: f32| {
        let (sn, cs) = a.sin_cos();
        (dx * cs - dy * sn, dx * sn + dy * cs)
    };
    // Flipper sprite: 98 of its 128 px long, pivoting 50 px above its centre.
    let flen = 46.0 / 128.0 * quad;
    let fq = flen * 128.0 / 98.0;
    let pivot = (64.0 - 14.0) / 128.0 * fq;
    let (near, far) = flipper_angles(pg, s, time);
    let flipper = |shoulder_cx: f32, shoulder_cy: f32, local: f32, tint: [f32; 3]| {
        let (ox, oy) = rot(angle, pg.dir * (shoulder_cx - 64.0) / 128.0 * quad, (shoulder_cy - 64.0) / 128.0 * quad);
        let a = angle + pg.dir * local;
        let (dx, dy) = rot(a, 0.0, pivot);
        Sprite { id: sprite::FLIPPER, x: cx + ox + dx, y: cy + oy + dy, half: fq / 2.0, angle: a, sx: pg.dir, alpha: 1.0, tint }
    };
    // Far flipper behind the body (in shade), then body, scarf, near flipper.
    out.push(flipper(52.0, 57.0, far, [0.62, 0.62, 0.66]));
    out.push(Sprite { id: sprite::PENGUIN[pose], x: cx, y: cy, half: quad / 2.0, angle, sx: pg.dir, alpha: 1.0, tint: WHITE });
    out.push(Sprite { id: sprite::SCARF, x: cx, y: cy, half: quad / 2.0, angle, sx: pg.dir, alpha: 1.0, tint: pg.scarf });
    out.push(flipper(46.0, 60.0, near, WHITE));
}

fn snowman_sprites(sm: &Snowman, s: f32, out: &mut Vec<Sprite>) {
    let p = sm.progress;
    // Each ball rolls into being in turn; then the face, arms and hat.
    let grow = |a: f32, b: f32| ((p - a) / (b - a)).clamp(0.0, 1.0);
    let k = [grow(0.0, 0.35), grow(0.35, 0.6), grow(0.6, 0.8)];
    let r = [BALLS[0] * s * k[0], BALLS[1] * s * k[1], BALLS[2] * s * k[2]];
    let ball_half = |r: f32| r * 64.0 / 58.0;
    let y0 = sm.y - r[0] * 0.9;
    let y1 = y0 - r[0] * 0.8 - r[1] * 0.8;
    let y2 = y1 - r[1] * 0.75 - r[2] * 0.85;
    let deco = grow(0.8, 1.0);
    if deco > 0.0 {
        // Twig arms out of the middle ball, behind it.
        let arm = 6.0 * s;
        out.push(Sprite { id: sprite::ARM, x: sm.x + r[1] + arm * 0.35, y: y1 - arm * 0.2, half: arm * 0.5, angle: 0.15, sx: 1.0, alpha: deco, tint: WHITE });
        out.push(Sprite { id: sprite::ARM, x: sm.x - r[1] - arm * 0.35, y: y1 - arm * 0.2, half: arm * 0.5, angle: -0.15, sx: -1.0, alpha: deco, tint: WHITE });
    }
    for (rad, y) in [(r[0], y0), (r[1], y1), (r[2], y2)] {
        if rad > 0.2 {
            out.push(Sprite { id: sprite::SNOWBALL, x: sm.x, y, half: ball_half(rad), angle: 0.0, sx: 1.0, alpha: 1.0, tint: WHITE });
        }
    }
    if deco > 0.0 {
        let coal = [0.08, 0.08, 0.1];
        let dot = |x: f32, y: f32, r: f32| Sprite { id: sprite::DISC[0], x, y, half: r / 0.42, angle: 0.0, sx: 1.0, alpha: deco, tint: coal };
        // Buttons down the middle ball.
        out.push(dot(sm.x + sm.face * r[1] * 0.25, y1 - r[1] * 0.35, 0.65 * s));
        out.push(dot(sm.x + sm.face * r[1] * 0.3, y1 + r[1] * 0.2, 0.65 * s));
        // Eyes and carrot, turned a little towards `face`.
        out.push(dot(sm.x + sm.face * r[2] * 0.15 - r[2] * 0.35, y2 - r[2] * 0.25, 0.55 * s));
        out.push(dot(sm.x + sm.face * r[2] * 0.15 + r[2] * 0.35, y2 - r[2] * 0.25, 0.55 * s));
        let nose = 4.5 * s;
        out.push(Sprite {
            id: sprite::CARROT,
            x: sm.x + sm.face * (r[2] * 0.3 + nose * 0.35),
            y: y2 + r[2] * 0.12,
            half: nose * 0.5,
            angle: 0.0,
            sx: sm.face,
            alpha: deco,
            tint: WHITE,
        });
    }
    let hat = grow(0.92, 1.0);
    if hat > 0.0 {
        let h = 5.5 * s;
        out.push(Sprite { id: sprite::HAT, x: sm.x, y: y2 - r[2] * 0.75 - h * 0.25, half: h * 0.5, angle: -0.12 * sm.face, sx: 1.0, alpha: hat, tint: WHITE });
    }
}

fn clump(rng: &mut Rng, x: f32, y: f32, v: (f32, f32), area: f32) -> Puff {
    Puff {
        x,
        y,
        vx: v.0,
        vy: v.1,
        r: (area / std::f32::consts::PI).sqrt(),
        alpha: 1.0,
        sprite: sprite::CLUMP[((rng.f() * 8.0) as usize).min(7)],
        angle: rng.range(0.0, 6.283),
        spin: rng.range(-6.0, 6.0),
        tau: 2.5,
        age: 0.0,
    }
}

fn powder(rng: &mut Rng, x: f32, y: f32, v: (f32, f32), s: f32) -> Puff {
    Puff {
        x,
        y,
        vx: v.0,
        vy: v.1,
        r: rng.range(0.8, 1.4) * s,
        alpha: 0.7,
        sprite: sprite::DISC[1],
        angle: 0.0,
        spin: 0.0,
        tau: 0.25,
        age: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pile::Ledge;

    const FLOOR: u64 = 100;
    const WIN: u64 = 1;

    fn piles() -> Vec<Pile> {
        let floor = Ledge { id: FLOOR, x0: 0.0, x1: 1600.0, y: 860.0, visible: vec![(0.0, 1600.0)], max_h: 16.0 };
        let win = Ledge { id: WIN, x0: 400.0, x1: 900.0, y: 300.0, visible: vec![(400.0, 900.0)], max_h: 12.0 };
        let mut v = vec![Pile::new(&floor, 3.0), Pile::new(&win, 3.0)];
        for p in &mut v {
            for h in p.h.iter_mut() {
                *h = 8.0;
            }
        }
        v
    }

    fn quiet() -> Visitors {
        let mut v = Visitors::new();
        v.penguins_on = false;
        v.plows_on = false;
        v
    }

    /// Same order as `Snow::step`: piles settle, then visitors move on them.
    fn tick(v: &mut Visitors, piles: &mut [Pile], puffs: &mut Vec<Puff>, rng: &mut Rng) {
        for p in piles.iter_mut() {
            p.relax();
        }
        v.step(1.0 / 60.0, piles, puffs, rng, 1.0, 1600.0, 900.0);
    }

    fn run(v: &mut Visitors, piles: &mut [Pile], puffs: &mut Vec<Puff>, rng: &mut Rng, secs: f32) {
        for _ in 0..(secs * 60.0) as usize {
            tick(v, piles, puffs, rng);
        }
    }

    fn walker(on: u64, x: f32, y: f32, dir: f32) -> Penguin {
        Penguin {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            dir,
            speed: 25.0,
            state: PState::Walk,
            timer: 1000.0,
            phase: 0.0,
            on: Some(on),
            on_x0: if on == WIN { 400.0 } else { 0.0 },
            scarf: SCARVES[0],
            chute: None,
            building: None,
        }
    }

    #[test]
    fn plow_clears_the_taskbar_and_pushes_the_snow_off_the_end() {
        let mut v = quiet();
        let mut ps = piles();
        ps.truncate(1);
        let before = ps[0].amount();
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(1));
        v.summon_plow();
        run(&mut v, &mut ps, &mut puffs, &mut rng, 16.0);
        assert_eq!(v.plows.len(), 1);
        let (x, dir) = (v.plows[0].x, v.plows[0].dir);
        let behind = ps[0].cell_at(x - dir * 60.0).unwrap();
        assert!(ps[0].h[behind] < 0.5, "cleared behind ({})", ps[0].h[behind]);
        run(&mut v, &mut ps, &mut puffs, &mut rng, 30.0);
        assert!(v.plows.is_empty(), "the plow drives off");
        assert!(ps[0].amount() < before * 0.1, "{} of {before} left", ps[0].amount());
    }

    #[test]
    fn a_penguin_keeps_its_heading_and_hops_down_from_a_window() {
        let mut v = quiet();
        let mut ps = piles();
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(4));
        v.penguins.push(walker(WIN, 820.0, 292.0, 1.0));
        let mut last_x = 820.0;
        let mut saw_air = false;
        for _ in 0..60 * 60 {
            tick(&mut v, &mut ps, &mut puffs, &mut rng);
            let Some(p) = v.penguins.first() else { break };
            assert!(p.dir > 0.0, "never turns around");
            assert!(p.x >= last_x - 0.01, "always heads right");
            last_x = p.x;
            saw_air |= p.state == PState::Air;
            if p.state == PState::Walk && p.on == Some(WIN) {
                let pile = ps.iter().find(|q| q.id == WIN).unwrap();
                assert!((p.y - surface_at(pile, p.x)).abs() < 0.01, "feet on the snow");
            }
        }
        assert!(saw_air, "hopped down off the window's edge");
        assert!(v.penguins.is_empty(), "walked off the right of the screen");
        assert!(ps[1].h.iter().any(|&h| h < 7.5), "left footprints");
    }

    #[test]
    fn closing_a_window_sends_its_visitors_down_by_parachute() {
        let mut v = quiet();
        let mut ps = piles();
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(5));
        v.penguins.push(walker(WIN, 600.0, 292.0, 1.0));
        v.plows.push(Plow {
            x: 500.0,
            y: 300.0,
            dir: 1.0,
            pile: Some(WIN),
            pile_x0: 400.0,
            front: 500.0,
            wheel: 0.0,
            smoke_t: 0.0,
            state: PlowState::Drive,
            chute: None,
            on_window: true,
            done: false,
        });
        v.snowmen.push(Snowman { id: 9, pile: WIN, pile_x0: 400.0, x: 700.0, y: 292.0, progress: 1.0, face: 1.0, owed: 0.0 });
        run(&mut v, &mut ps, &mut puffs, &mut rng, 0.5);
        // The window closes.
        ps.truncate(1);
        tick(&mut v, &mut ps, &mut puffs, &mut rng);
        assert_eq!(v.penguins[0].state, PState::Chute);
        assert_eq!(v.plows[0].state, PlowState::Chute);
        assert!(v.snowmen.is_empty() && !puffs.is_empty(), "the snowman falls apart");
        // They drift down, swaying, without landing on the taskbar, and leave.
        let mut xs = Vec::new();
        let mut out = Vec::new();
        for _ in 0..60 * 30 {
            tick(&mut v, &mut ps, &mut puffs, &mut rng);
            if let Some(p) = v.penguins.first() {
                assert_eq!(p.state, PState::Chute);
                xs.push(p.x);
            }
            out.clear();
            v.sprites(&ps, 1.0, &mut out);
        }
        assert!(v.penguins.is_empty() && v.plows.is_empty(), "gone past the bottom");
        let (mn, mx) = xs.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(mx - mn > 5.0, "swayed from side to side");
    }

    #[test]
    fn window_visitors_arrive_by_parachute_and_land() {
        let mut v = quiet();
        let mut ps = piles();
        ps[0].h.iter_mut().for_each(|h| *h = 0.0); // nothing for a taskbar plow to do
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(7));
        assert!(v.spawn_plow(&ps, &mut rng, 1.0, 1600.0, false), "the snowy window gets a plow");
        assert_eq!(v.plows[0].state, PlowState::Chute);
        run(&mut v, &mut ps, &mut puffs, &mut rng, 20.0);
        // It landed, drove across clearing the window, and left by parachute.
        assert!(ps[1].amount() < 500.0 * 8.0 * 0.4, "window plowed ({})", ps[1].amount());
    }

    #[test]
    fn penguins_hop_over_an_oncoming_plow_and_a_plow_waits_behind_one() {
        let mut v = quiet();
        let mut ps = piles();
        ps.truncate(1);
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(8));
        let plow = |x: f32, dir: f32| Plow {
            x,
            y: 860.0,
            dir,
            pile: Some(FLOOR),
            pile_x0: 0.0,
            front: x + dir * blade_offset(1.0),
            wheel: 0.0,
            smoke_t: 0.0,
            state: PlowState::Drive,
            chute: None,
            on_window: false,
            done: false,
        };
        v.penguins.push(walker(FLOOR, 800.0, 852.0, -1.0));
        v.plows.push(plow(600.0, 1.0));
        let mut hopped = false;
        for _ in 0..60 * 8 {
            tick(&mut v, &mut ps, &mut puffs, &mut rng);
            hopped |= v.penguins[0].state == PState::Air;
        }
        assert!(hopped, "hopped over the plow");
        assert!(v.penguins[0].x < v.plows[0].x && v.penguins[0].dir < 0.0, "landed behind it and carried on the same way");
        // Same direction: the plow slows behind the penguin instead of running it over.
        let mut w = quiet();
        w.penguins.push(walker(FLOOR, 700.0, 852.0, 1.0));
        w.plows.push(plow(600.0, 1.0));
        for _ in 0..60 * 10 {
            tick(&mut w, &mut ps, &mut puffs, &mut rng);
            let gap = w.penguins[0].x - (w.plows[0].x + blade_offset(1.0));
            assert!(gap > 0.0, "never drives into the penguin ({gap})");
        }
    }

    #[test]
    fn penguins_build_snowmen_out_of_the_snow_and_plows_knock_them_down() {
        let mut v = quiet();
        let mut ps = piles();
        ps.truncate(1);
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(9));
        v.penguins.push(walker(FLOOR, 300.0, 852.0, 1.0));
        let before = ps[0].amount();
        let mut built = false;
        for _ in 0..60 * 120 {
            tick(&mut v, &mut ps, &mut puffs, &mut rng);
            if v.snowmen.iter().any(|s| s.progress >= 1.0) {
                built = true;
                break;
            }
        }
        assert!(built, "a snowman was built in deep snow");
        assert!(ps[0].amount() < before - 200.0, "made of snow from the pile");
        let mut out = Vec::new();
        v.sprites(&ps, 1.0, &mut out);
        assert!(out.iter().any(|s| s.id == sprite::HAT) && out.iter().any(|s| s.id == sprite::CARROT));
        // A plow comes along and knocks it down.
        v.penguins.clear();
        let sx = v.snowmen[0].x;
        v.plows.push(Plow {
            x: sx - 150.0,
            y: 860.0,
            dir: 1.0,
            pile: Some(FLOOR),
            pile_x0: 0.0,
            front: sx - 150.0 + blade_offset(1.0),
            wheel: 0.0,
            smoke_t: 0.0,
            state: PlowState::Drive,
            chute: None,
            on_window: false,
            done: false,
        });
        run(&mut v, &mut ps, &mut puffs, &mut rng, 5.0);
        assert!(v.snowmen.is_empty(), "the plow knocked it over");
    }

    #[test]
    fn visitors_ride_along_with_a_moved_window() {
        let mut v = quiet();
        let mut ps = piles();
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(10));
        let mut pg = walker(WIN, 600.0, 292.0, 1.0);
        pg.state = PState::Idle;
        pg.timer = 100.0;
        v.penguins.push(pg);
        tick(&mut v, &mut ps, &mut puffs, &mut rng);
        // Drag the window 100 px right and 50 px down.
        let moved = Ledge { id: WIN, x0: 500.0, x1: 1000.0, y: 350.0, visible: vec![(500.0, 1000.0)], max_h: 12.0 };
        ps[1] = Pile::new(&moved, 3.0);
        tick(&mut v, &mut ps, &mut puffs, &mut rng);
        assert!((v.penguins[0].x - 700.0).abs() < 1.0 && (v.penguins[0].y - 350.0).abs() < 1.0);
    }

    #[test]
    fn sliding_glides_over_the_snow_and_rows_with_its_flippers() {
        let mut v = quiet();
        let mut ps = piles();
        ps.truncate(1);
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(11));
        let mut pg = walker(FLOOR, 300.0, 852.0, 1.0);
        pg.state = PState::Slide;
        pg.vx = 70.0;
        pg.timer = 5.0;
        v.penguins.push(pg);
        // Let the pile settle first (its rounded ends shed their excess).
        for _ in 0..600 {
            ps[0].relax();
        }
        let before = ps[0].amount();
        let mut rowed = false;
        let mut min_angle = f32::MAX;
        for _ in 0..60 * 4 {
            let speed = v.penguins[0].vx;
            tick(&mut v, &mut ps, &mut puffs, &mut rng);
            if v.penguins[0].state != PState::Slide {
                break;
            }
            rowed |= v.penguins[0].vx > speed + 1.0;
            let (near, _) = flipper_angles(&v.penguins[0], 1.0, v.time);
            min_angle = min_angle.min(near);
        }
        assert!(rowed, "pushed itself along with its flippers");
        assert!(min_angle < -0.5, "flippers swing through a stroke ({min_angle})");
        // (A trough would remove thousands; the ends still shed a trickle.)
        assert!((ps[0].amount() - before).abs() < before * 0.005, "the snow is left as it was ({} vs {before})", ps[0].amount());
    }

    #[test]
    fn flippers_follow_the_snowman_work() {
        let mut pg = walker(FLOOR, 300.0, 852.0, 1.0);
        pg.state = PState::Build;
        let mut ranges = Vec::new();
        for timer in [6.5, 3.5, 1.0] {
            pg.timer = timer;
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for k in 0..60 {
                pg.phase = k as f32 * 0.2;
                let (near, far) = flipper_angles(&pg, 1.0, 0.0);
                lo = lo.min(near.min(far));
                hi = hi.max(near.max(far));
            }
            ranges.push((lo, hi));
        }
        // Patting: both flippers move a good deal, and reach higher as it grows.
        assert!(ranges[0].1 - ranges[0].0 > 0.6, "{ranges:?}");
        assert!(ranges[1].0 < ranges[0].0, "reaches higher for the upper balls: {ranges:?}");
    }

    #[test]
    fn nothing_breaks_without_any_surfaces() {
        let mut v = Visitors::new();
        v.summon_plow();
        v.summon_penguin();
        let (mut puffs, mut rng) = (Vec::new(), Rng::new(6));
        let mut none: Vec<Pile> = Vec::new();
        run(&mut v, &mut none, &mut puffs, &mut rng, 5.0);
        assert!(v.plows.is_empty() && v.penguins.is_empty());
        let mut out = Vec::new();
        v.sprites(&none, 1.0, &mut out);
    }
}

#[cfg(test)]
mod pose_dump {
    use super::*;

    /// `SNOW_POSES_OUT=/path cargo test pose_dump -- --ignored` writes sprites of
    /// penguins in each activity (several moments each) for visual inspection.
    #[test]
    #[ignore]
    fn pose_dump() {
        let mut out = String::new();
        let mut row = |label: &str, y: f32, frames: Vec<Penguin>, time: f32| {
            out += &format!("# {label}\n");
            for (k, pg) in frames.iter().enumerate() {
                let mut v = Vec::new();
                let mut pg2 = Penguin { x: 60.0 + k as f32 * 70.0, y, ..*pg };
                pg2.chute = None;
                penguin_sprites(&pg2, 3.0, time + k as f32 * 0.07, &mut v);
                for q in v {
                    out += &format!("V {} {} {} {} {} {} {} {} {} {}\n", q.id, q.x, q.y, q.half, q.angle, q.sx, q.alpha, q.tint[0], q.tint[1], q.tint[2]);
                }
            }
        };
        let base = Penguin {
            x: 0.0,
            y: 0.0,
            vx: 0.0,
            vy: 0.0,
            dir: 1.0,
            speed: 22.0,
            state: PState::Walk,
            timer: 5.0,
            phase: 0.0,
            on: None,
            on_x0: 0.0,
            scarf: SCARVES[0],
            chute: None,
            building: None,
        };
        let walk: Vec<Penguin> = (0..8).map(|k| Penguin { phase: k as f32 * 0.8, ..base }).collect();
        let build: Vec<Penguin> = (0..8).map(|k| Penguin { state: PState::Build, phase: k as f32 * 0.8, timer: 7.0 - k as f32 * 0.85, ..base }).collect();
        let slide: Vec<Penguin> = (0..8).map(|k| Penguin { state: PState::Slide, phase: k as f32 * 0.8, vx: 30.0, timer: 3.0, ..base }).collect();
        let other: Vec<Penguin> = vec![
            Penguin { state: PState::Air, ..base },
            Penguin { state: PState::Air, ..base },
            Penguin { state: PState::Chute, ..base },
            Penguin { state: PState::Idle, ..base },
            Penguin { state: PState::Walk, dir: -1.0, phase: 1.2, ..base },
            Penguin { state: PState::Build, dir: -1.0, phase: 1.0, timer: 5.0, ..base },
        ];
        row("walk", 120.0, walk, 0.0);
        row("build", 240.0, build, 0.0);
        row("slide", 330.0, slide, 0.0);
        row("air chute idle left", 460.0, other, 0.0);
        std::fs::write(std::env::var("SNOW_POSES_OUT").unwrap(), out).unwrap();
    }
}
