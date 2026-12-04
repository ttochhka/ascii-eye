mod settings;
use settings::{Settings, DEFAULT_COLOR};
use std::fmt::Write as FmtWrite;
use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};

static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);
const FRAME_TIME: Duration = Duration::from_nanos(16_666_667);
const RAMP: &[u8] = b" .,:;irsXA253hMHGS#9B&@";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    glyph: u8,
    rgb: [u8; 3],
}

impl Cell {
    const EMPTY: Self = Self {
        glyph: b' ',
        rgb: [16, 9, 12],
    };
}

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp01((x - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}
fn tone(value: f32, rgb: [f32; 3]) -> Cell {
    let index = (clamp01(value) * (RAMP.len() - 1) as f32).round() as usize;
    Cell {
        glyph: RAMP[index],
        rgb: rgb.map(|v| ((v.clamp(0.0, 255.0) / 8.0).round() * 8.0).min(255.0) as u8),
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    x: f32,
    y: f32,
}

#[derive(Default)]
struct Tracker {
    position: Point,
    velocity: Point,
    target: Point,
}
impl Tracker {
    fn aim(&mut self, col: u16, row: u16, width: u16, height: u16) {
        self.target = Point {
            x: ((col as f32 + 0.5) / width.max(1) as f32 * 2.0 - 1.0).clamp(-1.0, 1.0) * 0.24,
            y: ((row as f32 + 0.5) / height.max(1) as f32 * 2.0 - 1.0).clamp(-1.0, 1.0) * 0.105,
        };
    }

    // Exact critically damped spring solution: stable even after a slow frame.
    fn step(&mut self, dt: f32) {
        let omega = 13.0;
        let dt = dt.clamp(0.0, 0.1);
        let decay = (-omega * dt).exp();
        for (p, v, target) in [
            (&mut self.position.x, &mut self.velocity.x, self.target.x),
            (&mut self.position.y, &mut self.velocity.y, self.target.y),
        ] {
            let delta = *p - target;
            let c = *v + omega * delta;
            *p = target + (delta + c * dt) * decay;
            *v = (*v - omega * c * dt) * decay;
        }
    }
}

fn blink_at(seconds: f32) -> f32 {
    let phase = seconds.rem_euclid(7.4);
    if phase < 6.95 {
        0.0
    } else if phase < 7.08 {
        smoothstep(6.95, 7.08, phase)
    } else {
        1.0 - smoothstep(7.08, 7.4, phase)
    }
}

// All geometry uses horizontal-cell units; a terminal cell is usually twice as tall.
struct Geometry {
    cx: f32,
    cy: f32,
    radius: f32,
    aspect: f32,
}
impl Geometry {
    fn new(width: u16, height: u16, aspect: f32) -> Self {
        let art_height = height.saturating_sub(2) as f32;
        Self {
            cx: width as f32 * 0.5,
            cy: art_height * 0.5,
            radius: (width as f32 * 0.455)
                .min(art_height * aspect / 1.32)
                .max(1.0),
            aspect,
        }
    }
    fn point(&self, col: u16, row: u16) -> Point {
        Point {
            x: (col as f32 + 0.5 - self.cx) / self.radius,
            y: (row as f32 + 0.5 - self.cy) * self.aspect / self.radius,
        }
    }
}

#[cfg(test)]
fn sample(p: Point, gaze: Point, blink: f32, pixel: f32) -> Cell {
    sample_color(p, gaze, blink, pixel, DEFAULT_COLOR)
}

fn sample_color(p: Point, gaze: Point, blink: f32, pixel: f32, color: [u8; 3]) -> Cell {
    let x = p.x;
    let y = p.y;
    let ax = x.abs();
    if ax > 1.06 {
        return Cell::EMPTY;
    }
    let almond = (1.0 - x * x).max(0.0).powf(0.68);
    let opening = 1.0 - 0.985 * clamp01(blink);
    let upper = -0.43 * almond * opening + 0.028 * x;
    let lower = 0.34 * almond * opening + 0.028 * x;
    let lid_distance = (y - upper).abs().min((y - lower).abs());
    let edge = pixel.max(0.008);

    if ax < 1.015 && lid_distance < edge * 1.05 {
        let wet = clamp01(1.0 - lid_distance / (edge * 1.05));
        let mut c = tone(
            0.42 + 0.45 * wet,
            [165.0 + 75.0 * wet, 58.0 + 48.0 * wet, 62.0 + 48.0 * wet],
        );
        if y < (upper + lower) * 0.5 {
            c.glyph = if x < -0.3 {
                b'/'
            } else if x > 0.3 {
                b'\\'
            } else {
                b'_'
            };
        }
        return c;
    }
    if ax >= 1.0 || y < upper || y > lower {
        // Lid folds, orbital shadow and sparse short lashes, not a rectangular mask.
        let fold = upper - 0.072 * almond - 0.025;
        if ax < 0.97 && (y - fold).abs() < edge * 0.7 {
            return tone(0.28, [100.0, 38.0, 43.0]);
        }
        let distance = if y < upper { upper - y } else { y - lower };
        // Short individually spaced lashes and a second lower-lid skin fold.
        let lash = (x * 68.0 + (x * 7.0).sin() * 2.0).sin();
        if y < upper && distance < 0.055 && distance > edge && ax < 0.92 && lash > 0.88 {
            return Cell {
                glyph: if x < 0.0 { b'/' } else { b'\\' },
                rgb: [88, 48, 52],
            };
        }
        if y > lower && ax < 0.85 && (distance - 0.065 * almond).abs() < edge * 0.5 {
            return tone(0.20, [72.0, 37.0, 42.0]);
        }
        let shade = (-distance * 19.0).exp() * almond;
        if shade > 0.04 {
            let grain = (x * 91.0 + y * 37.0).sin() * (x * 31.0 - y * 83.0).cos();
            return tone(
                shade * (0.27 + 0.08 * grain),
                [85.0 * shade + 16.0, 27.0 * shade + 9.0, 34.0 * shade + 12.0],
            );
        }
        return Cell::EMPTY;
    }

    let ix = x - gaze.x;
    let iy = y - gaze.y;
    let r = ix.hypot(iy);
    let theta = iy.atan2(ix);
    let iris_radius = 0.355;
    let pupil_radius = 0.122;
    let lid_shadow = smoothstep(0.0, 0.085, y - upper);
    let bottom_shadow = smoothstep(0.0, 0.07, lower - y);
    let occlusion = (0.40 + 0.60 * lid_shadow) * (0.70 + 0.30 * bottom_shadow);
    let mut cell;
    if r < iris_radius {
        if r < pupil_radius {
            // A black aperture, with charcoal ASCII volume rather than an empty cutout.
            let rim = smoothstep(pupil_radius * 0.82, pupil_radius, r);
            cell = tone(0.70 + 0.22 * (1.0 - rim), [7.0 + rim * 18.0, 3.0, 6.0]);
        } else {
            let radial = (r - pupil_radius) / (iris_radius - pupil_radius);
            // Nested, curved radial fibers, not random per-frame noise. Attenuate
            // the finest layer when the terminal cannot resolve it.
            let warp = (theta * 13.0 + radial * 8.0).sin();
            let fibers = (theta * 119.0 + 3.0 * warp + radial * 9.0).sin();
            let fine = (theta * 237.0 + radial * 19.0 + warp * 5.0).sin();
            let micro = (theta * 359.0 - radial * 37.0).cos();
            let detail = (r / (pixel * 70.0)).clamp(0.0, 1.0);
            let spokes = (theta * 61.0 - r * 36.0 + (theta * 17.0).sin() * 2.0).cos();
            let crypts = ((theta * 43.0 + r * 67.0).sin() * (theta * 29.0 - r * 104.0).cos())
                .max(0.0)
                .powi(3);
            let collar_radius = 0.28 + 0.035 * (theta * 23.0).sin();
            let collarette = (-(radial - collar_radius).powi(2) * 700.0).exp();
            let furrows =
                (radial * 88.0 + warp * 2.0).sin().max(0.0) * smoothstep(0.60, 0.95, radial);
            let limbal = (1.0 - 0.88 * smoothstep(0.85, 1.0, radial)) * (1.0 - 0.15 * furrows);
            let texture = clamp01(
                0.56 + 0.19 * fibers + detail * (0.08 * fine + 0.035 * micro) + 0.11 * spokes
                    - 0.32 * crypts
                    + 0.15 * collarette
                    - 0.08 * furrows,
            );
            let dome = (1.0 - (r / iris_radius).powi(2)).max(0.0).sqrt();
            let light = texture * limbal * occlusion * (0.76 + 0.24 * dome);
            // All RGB channels derive from the user's color. Even black/white
            // retain relief, while saturated colors keep their chosen hue.
            let sheen = 10.0 * dome * texture;
            cell = tone(
                0.20 + light * 0.77,
                color.map(|v| v as f32 * (0.12 + 0.95 * light) + sheen),
            );
            // Orientation-specific ASCII accents reinforce radial striations.
            if fibers > 0.76 && radial < 0.88 {
                cell.glyph = if theta.sin().abs() > 0.85 {
                    b'|'
                } else if theta.cos().abs() > 0.85 {
                    b'-'
                } else if ix * iy > 0.0 {
                    b'\\'
                } else {
                    b'/'
                };
            }
        }
        // Fixed corneal light source with slight gaze parallax: two crisp catchlights and halo.
        let hx = ix + 0.09 + gaze.x * 0.15;
        let hy = iy + 0.105 + gaze.y * 0.15;
        let highlight = (hx / 0.047).powi(2) + (hy / 0.030).powi(2);
        let secondary = ((ix - 0.058) / 0.018).powi(2) + ((iy + 0.065) / 0.017).powi(2);
        if highlight < 1.0 || secondary < 1.0 {
            cell = Cell {
                glyph: if highlight < 0.55 { b'@' } else { b'+' },
                rgb: [255, 240, 224],
            };
        } else if highlight < 2.4 {
            cell.rgb = [192, 184, 176];
            cell.glyph = b'*';
        } else {
            // Thin lower corneal crescent and a smaller third catchlight.
            let crescent = (r - 0.295).abs() < edge * 0.65 && iy > 0.17 && ix > -0.12 && ix < 0.19;
            let third = ((ix + 0.045) / 0.013).powi(2) + ((iy + 0.155) / 0.012).powi(2);
            if third < 1.0 {
                cell = Cell {
                    glyph: b'+',
                    rgb: [224, 232, 240],
                };
            } else if crescent {
                cell.rgb = cell.rgb.map(|v| v.saturating_add(28));
                cell.glyph = b'~';
            }
        }
    } else {
        let globe = (1.0 - (x * 0.75).powi(2) - (y * 1.3).powi(2))
            .max(0.0)
            .sqrt();
        let shade = (0.30 + 0.65 * globe) * occlusion;
        let grain = (x * 137.0 + y * 79.0).sin() * (x * 71.0 - y * 139.0).sin();
        let limbus_shadow = 1.0 - 0.19 * (-(r - iris_radius).max(0.0) * 40.0).exp();
        let pearly = 0.018 * (x * 23.0 + y * 41.0).cos();
        cell = tone(
            0.30 + shade * limbus_shadow * 0.57 + grain * 0.025 + pearly,
            [
                105.0 + 137.0 * shade,
                78.0 + 142.0 * shade,
                81.0 + 132.0 * shade,
            ],
        );
        // Branching veins emerge at the corners and fade toward the iris.
        let reach = smoothstep(0.38, 0.98, ax);
        let mut vein = 0.0_f32;
        for i in 0..7 {
            let n = i as f32;
            let base = (n - 3.0) * 0.091;
            let curve = base * (0.3 + 0.7 * ax) + 0.019 * (ax * (17.0 + n * 3.0) + n * 2.1).sin();
            let branch = curve + (0.80 - ax).max(0.0) * (n * 1.7).sin() * 0.25;
            let width = edge * 0.40 + 0.002;
            vein = vein.max((1.0 - ((y - curve).abs() / width)).max(0.0) * reach);
            vein = vein.max((1.0 - ((y - branch).abs() / (width * 0.65))).max(0.0) * reach * 0.65);
        }
        if vein > 0.20 {
            cell.rgb = [
                (155.0 + 70.0 * shade) as u8,
                (85.0 * (1.0 - vein) + 25.0) as u8,
                (77.0 * (1.0 - vein) + 30.0) as u8,
            ];
            cell.glyph = if vein > 0.65 { b'~' } else { b':' };
        }
        // Moist tear ducts in the inner and outer corners.
        if ax > 0.90 {
            cell = tone(0.58, [185.0, 78.0, 85.0]);
        }
    }
    cell
}

fn put_text(frame: &mut [Cell], width: u16, row: u16, text: &str, rgb: [u8; 3]) {
    let width = width as usize;
    let start = row as usize * width;
    for (i, glyph) in text.bytes().take(width).enumerate() {
        if let Some(cell) = frame.get_mut(start + i) {
            *cell = Cell {
                glyph: if glyph.is_ascii_graphic() || glyph == b' ' {
                    glyph
                } else {
                    b'?'
                },
                rgb,
            };
        }
    }
}

#[cfg(test)]
fn render(width: u16, height: u16, gaze: Point, blink: f32, aspect: f32, frame: &mut Vec<Cell>) {
    render_color(width, height, gaze, blink, aspect, DEFAULT_COLOR, frame);
}

fn render_color(
    width: u16,
    height: u16,
    gaze: Point,
    blink: f32,
    aspect: f32,
    color: [u8; 3],
    frame: &mut Vec<Cell>,
) {
    frame.resize(width as usize * height as usize, Cell::EMPTY);
    frame.fill(Cell::EMPTY);
    if width == 0 || height == 0 {
        return;
    }
    if width < 40 || height < 14 {
        put_text(
            frame,
            width,
            height / 2,
            "Please resize: at least 40 x 14",
            [224, 120, 112],
        );
    } else {
        let geometry = Geometry::new(width, height, aspect);
        for row in 0..height.saturating_sub(2) {
            for col in 0..width {
                frame[row as usize * width as usize + col as usize] = sample_color(
                    geometry.point(col, row),
                    gaze,
                    blink,
                    1.0 / geometry.radius,
                    color,
                );
            }
        }
    }
    put_text(
        frame,
        width,
        height - 1,
        " ASCII EYE | mouse | S: settings | B: blink | Esc/q/Ctrl-C: quit",
        [144, 88, 88],
    );
}

// Changed spans only, explicit row positioning (no newline/autowrap scroll), one flush.
fn encode_frame(width: u16, frame: &[Cell], previous: &[Cell], out: &mut String) {
    out.clear();
    if width == 0 {
        return;
    }
    let mut color = None;
    for (row, cells) in frame.chunks(width as usize).enumerate() {
        let mut col = 0;
        while col < cells.len() {
            let index = row * width as usize + col;
            if previous.get(index) == Some(&cells[col]) {
                col += 1;
                continue;
            }
            write!(out, "\x1b[{};{}H", row + 1, col + 1).unwrap();
            while col < cells.len() {
                let index = row * width as usize + col;
                if previous.get(index) == Some(&cells[col]) {
                    break;
                }
                let cell = cells[col];
                if color != Some(cell.rgb) {
                    write!(
                        out,
                        "\x1b[38;2;{};{};{}m",
                        cell.rgb[0], cell.rgb[1], cell.rgb[2]
                    )
                    .unwrap();
                    color = Some(cell.rgb);
                }
                out.push(cell.glyph as char);
                col += 1;
            }
        }
    }
    if !out.is_empty() {
        out.push_str("\x1b[0m");
    }
}

fn restore_terminal() {
    if TERMINAL_ACTIVE.swap(false, Ordering::SeqCst) {
        // Separate attempts: an output failure must not prevent restoring termios.
        let _ = execute!(io::stdout(), DisableMouseCapture);
        let _ = io::stdout().write_all(b"\x1b[0m\x1b[?7h");
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}
struct TerminalGuard;
impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        let guard = Self;
        TERMINAL_ACTIVE.store(true, Ordering::SeqCst);
        terminal::enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture, Hide)?;
        // Crossterm enables 1003 any-motion + 1006 SGR; disable wrap to protect bottom row.
        io::stdout().write_all(b"\x1b[?7l\x1b[48;2;8;5;8m\x1b[2J")?;
        Ok(guard)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

struct Options {
    aspect: f32,
    blink: bool,
    snapshot: bool,
    color: [u8; 3],
}
fn options() -> Result<Option<Options>, String> {
    let mut result = Options {
        aspect: 2.0,
        blink: true,
        snapshot: false,
        color: settings::config_path()
            .map(|p| settings::load(&p))
            .unwrap_or(DEFAULT_COLOR),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("ascii-eye [--color '#RRGGBB'] [--aspect 2.0] [--no-blink] [--snapshot]\nМышь: плавное слежение. S: настройки. B: моргание. Esc/q/Ctrl-C: выход.\nНастройки: #RRGGBB, Backspace/Delete; стрелки влево/вправо: палитра; Tab: канал RGB; вверх/вниз: +/-5. Enter: сохранить; Esc/S: отмена.\n--color: цвет на этот запуск (приоритет над сохранённым).\n--aspect: высота/ширина ячейки (1.0..3.0).\n--snapshot: ASCII-кадр 120x40 без терминала.");
                return Ok(None);
            }
            "--color" => {
                result.color = settings::parse_color(&args.next().ok_or("Missing --color value")?)?;
            }
            "--no-blink" => result.blink = false,
            "--snapshot" => result.snapshot = true,
            "--aspect" => {
                result.aspect = args
                    .next()
                    .ok_or("Missing --aspect value")?
                    .parse()
                    .map_err(|_| "Invalid --aspect number")?;
                if !result.aspect.is_finite() || !(1.0..=3.0).contains(&result.aspect) {
                    return Err("--aspect must be between 1.0 and 3.0".into());
                }
            }
            _ => return Err(format!("Unknown option: {arg}; use --help")),
        }
    }
    Ok(Some(result))
}

fn run(mut opts: Options) -> io::Result<()> {
    if opts.snapshot {
        let mut frame = Vec::new();
        render_color(
            120,
            40,
            Point::default(),
            0.0,
            opts.aspect,
            opts.color,
            &mut frame,
        );
        let mut out = io::stdout().lock();
        for row in frame.chunks(120) {
            let bytes: Vec<u8> = row.iter().map(|c| c.glyph).collect();
            out.write_all(&bytes)?;
            out.write_all(b"\n")?;
        }
        return Ok(());
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "Interactive mode requires a terminal. Use --snapshot for plain ASCII output.",
        ));
    }
    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        old_hook(info);
    }));
    let _terminal = TerminalGuard::enter()?;
    let (mut width, mut height) = terminal::size()?;
    let mut tracker = Tracker::default();
    let mut frame = Vec::new();
    let mut previous = Vec::new();
    let mut output = String::new();
    let start = Instant::now();
    let mut last = start;
    let mut next = start;
    let mut menu: Option<Settings> = None;
    let mut status = String::new();
    loop {
        let now = Instant::now();
        if now >= next {
            tracker.step(now.duration_since(last).as_secs_f32());
            last = now;
            let blink = if opts.blink {
                blink_at(start.elapsed().as_secs_f32())
            } else {
                0.0
            };
            let color = menu.as_ref().map(|m| m.preview).unwrap_or(opts.color);
            render_color(
                width,
                height,
                tracker.position,
                if menu.is_some() { 0.0 } else { blink },
                opts.aspect,
                color,
                &mut frame,
            );
            if let Some(menu) = &menu {
                for (row, line) in menu
                    .lines()
                    .iter()
                    .enumerate()
                    .take(height.saturating_sub(2) as usize)
                {
                    let start = row * width as usize;
                    let end = start + width as usize;
                    frame[start..end].fill(Cell::EMPTY);
                    put_text(&mut frame, width, row as u16, line, [200, 210, 224]);
                }
            }
            if height > 1 {
                let line = format!(" Color: {} | {}", settings::hex(color), status);
                put_text(&mut frame, width, height - 2, &line, [170, 180, 195]);
            }
            encode_frame(width, &frame, &previous, &mut output);
            if !output.is_empty() {
                // Reset emits the default background; set our dark background each batch.
                let mut stdout = io::stdout();
                stdout.write_all(b"\x1b[48;2;8;5;8m")?;
                stdout.write_all(output.as_bytes())?;
                stdout.flush()?;
            }
            std::mem::swap(&mut previous, &mut frame);
            next += FRAME_TIME;
            if next <= Instant::now() {
                next = Instant::now() + FRAME_TIME;
            }
        }
        if event::poll(next.saturating_duration_since(Instant::now()))? {
            // Bound event draining so a high-rate mouse cannot starve rendering.
            for _ in 0..256 {
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if key.code == KeyCode::Char('c')
                            && key.modifiers.contains(KeyModifiers::CONTROL)
                        {
                            return Ok(());
                        }
                        if let Some(active) = &mut menu {
                            match key.code {
                                KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char('S') => {
                                    menu = None;
                                    status = "Cancelled - previous color restored".into();
                                }
                                KeyCode::Enter => {
                                    if let Some(color) = active.confirm() {
                                        opts.color = color;
                                        status = match settings::config_path() {
                                            Some(path) => match settings::save(&path, color) {
                                                Ok(()) => "Color saved".into(),
                                                Err(_) => "Color applied; save failed (config not writable)".into(),
                                            },
                                            None => "Color applied; no HOME/XDG config directory".into(),
                                        };
                                        menu = None;
                                    }
                                }
                                code => active.edit(code),
                            }
                        } else {
                            match key.code {
                                KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                                KeyCode::Char('s') | KeyCode::Char('S')
                                    if key.kind == KeyEventKind::Press =>
                                {
                                    menu = Some(Settings::new(opts.color));
                                    status.clear();
                                }
                                KeyCode::Char('b') | KeyCode::Char('B')
                                    if key.kind == KeyEventKind::Press =>
                                {
                                    opts.blink = !opts.blink
                                }
                                _ => {}
                            }
                        }
                    }
                    Event::Mouse(mouse) => tracker.aim(mouse.column, mouse.row, width, height),
                    Event::Resize(w, h) => {
                        width = w;
                        height = h;
                        previous.clear();
                        io::stdout().write_all(b"\x1b[48;2;8;5;8m\x1b[2J")?;
                    }
                    _ => {}
                }
                if Instant::now() >= next || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
}

fn main() {
    let result = match options() {
        Ok(Some(opts)) => run(opts).map_err(|e| e.to_string()),
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    if let Err(error) = result {
        restore_terminal();
        eprintln!("ascii-eye: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spring_converges_without_overshoot() {
        let mut t = Tracker::default();
        t.aim(120, 40, 120, 40);
        for _ in 0..180 {
            t.step(1.0 / 60.0);
            assert!(t.position.x >= 0.0 && t.position.x <= t.target.x + 1e-6);
            assert!(t.position.y.is_finite());
        }
        assert!((t.position.x - t.target.x).abs() < 1e-5);
        assert!((t.position.y - t.target.y).abs() < 1e-5);
    }
    #[test]
    fn ascii_and_dimensions_for_all_sizes() {
        let mut frame = Vec::new();
        for (w, h) in [(0, 0), (1, 1), (39, 13), (40, 14), (120, 40), (180, 60)] {
            for blink in [0.0, 0.5, 1.0] {
                render(w, h, Point { x: 0.24, y: -0.105 }, blink, 2.0, &mut frame);
                assert_eq!(frame.len(), w as usize * h as usize);
                assert!(frame.iter().all(|c| (b' '..=b'~').contains(&c.glyph)));
            }
        }
    }
    #[test]
    fn physical_coordinates_are_aspect_correct() {
        let g = Geometry::new(120, 40, 2.0);
        let a = g.point(50, 10);
        let b = g.point(52, 11);
        assert!(((b.x - a.x) - (b.y - a.y)).abs() < 1e-6);
    }
    #[test]
    fn blink_is_bounded_and_periodic() {
        for i in 0..1000 {
            let b = blink_at(i as f32 * 0.023);
            assert!((0.0..=1.0).contains(&b));
        }
        assert_eq!(blink_at(0.0), 0.0);
        assert!(blink_at(7.08) > 0.99);
        assert!(blink_at(7.4) < 0.001);
    }
    #[test]
    fn diff_skips_identical_frames() {
        let mut frame = Vec::new();
        render(80, 24, Point::default(), 0.0, 2.0, &mut frame);
        let mut output = String::new();
        encode_frame(80, &frame, &[], &mut output);
        assert!(output.contains("\x1b[38;2;"));
        assert!(output.is_ascii());
        encode_frame(80, &frame, &frame, &mut output);
        assert!(output.is_empty());
    }
    #[test]
    fn arbitrary_colors_reach_rendered_iris() {
        let p = Point { x: 0.22, y: 0.05 };
        let mut outputs = Vec::new();
        for color in [
            [245, 21, 63],
            [17, 234, 91],
            [31, 83, 249],
            [121, 46, 209],
            [0, 0, 0],
            [255, 255, 255],
        ] {
            let cell = sample_color(p, Point::default(), 0.0, 0.01, color);
            for a in 0..3 {
                for b in 0..3 {
                    if color[a] as i16 > color[b] as i16 + 20 {
                        assert!(cell.rgb[a] > cell.rgb[b]);
                    }
                }
            }
            outputs.push(cell.rgb);
            let mut frame = Vec::new();
            render_color(120, 40, Point::default(), 0.0, 2.0, color, &mut frame);
            assert_eq!(frame.len(), 4800);
            assert!(frame.iter().all(|c| (32..=126).contains(&c.glyph)));
            let g = Geometry::new(120, 40, 2.0);
            assert_eq!(
                frame[20 * 120 + 70],
                sample_color(
                    g.point(70, 20),
                    Point::default(),
                    0.0,
                    1.0 / g.radius,
                    color
                )
            );
        }
        outputs.sort();
        outputs.dedup();
        assert_eq!(outputs.len(), 6);
    }
    #[test]
    fn render_performance_120x40() {
        let start = Instant::now();
        let mut frame = Vec::new();
        for i in 0..600 {
            render_color(
                120,
                40,
                Point {
                    x: (i as f32 * 0.02).sin() * 0.24,
                    y: 0.02,
                },
                0.0,
                2.0,
                DEFAULT_COLOR,
                &mut frame,
            );
            std::hint::black_box(&frame);
        }
        eprintln!(
            "120x40 render average: {:.3} ms",
            start.elapsed().as_secs_f64() * 1000.0 / 600.0
        );
    }
    #[test]
    fn iris_is_red_and_highlight_is_bright() {
        let iris = sample(Point { x: 0.22, y: 0.05 }, Point::default(), 0.0, 0.01);
        assert!(iris.rgb[0] > iris.rgb[1] * 2);
        let highlight = sample(
            Point {
                x: -0.09,
                y: -0.105,
            },
            Point::default(),
            0.0,
            0.01,
        );
        assert_eq!(highlight.glyph, b'@');
        assert_eq!(highlight.rgb[0], 255);
    }
}
