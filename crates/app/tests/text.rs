//! How sharply the patched renderer in `vendor` draws small text.

use slint::platform::software_renderer::{set_text_smoothing, MinimalSoftwareWindow, RepaintBufferType, TextSmoothing};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, PhysicalSize, PlatformError, Rgb8Pixel};
use std::rc::Rc;

const WIDTH: usize = 40;
const HEIGHT: usize = 40;

slint::slint! {
    #[edition = "1.19"]
    export component Letter inherits Window {
        in property <color> ink: white;
        in property <color> paper: black;
        in property <length> left: 4px;
        background: root.paper;
        Text { x: root.left; y: 4px; text: "E"; font-family: "Segoe UI"; font-size: 13px; color: root.ink; }
    }
}

struct Screen(Rc<MinimalSoftwareWindow>);
impl Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

fn draw(ink: slint::Color) -> Vec<Rgb8Pixel> {
    let pixels = draw_on(ink, slint::Color::from_rgb_u8(0, 0, 0));
    assert!(pixels.iter().any(|p| p.r > 100 || p.g > 100 || p.b > 100), "nothing was drawn");
    pixels
}

/// Each test has its own thread, and Slint a platform for each.
fn draw_on(ink: slint::Color, paper: slint::Color) -> Vec<Rgb8Pixel> {
    draw_at(4.0, ink, paper)
}

fn draw_at(left: f32, ink: slint::Color, paper: slint::Color) -> Vec<Rgb8Pixel> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Screen(window.clone()))).unwrap();
    let letter = Letter::new().unwrap();
    letter.set_ink(ink);
    letter.set_paper(paper);
    letter.set_left(left);
    letter.show().unwrap();
    window.set_size(PhysicalSize::new(WIDTH as u32, HEIGHT as u32));
    let mut pixels = vec![Rgb8Pixel::default(); WIDTH * HEIGHT];
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, WIDTH);
    }));
    pixels
}

#[test]
fn the_bars_of_an_e_fill_whole_rows() {
    let pixels = draw(slint::Color::from_rgb_u8(255, 255, 255));
    // A column that crosses the three bars but not the stem.
    let column: Vec<u8> = (0..HEIGHT).map(|y| pixels[y * WIDTH + 8].g).collect();
    let lit: Vec<u8> = column.into_iter().filter(|v| *v > 25).collect();
    assert_eq!(lit.len(), 3, "a bar is smeared over two rows: {lit:?}");
}

#[test]
fn dark_text_on_a_light_button_stays_grey() {
    set_text_smoothing(TextSmoothing::Rgb);
    let pixels = draw_on(slint::Color::from_rgb_u8(0, 0, 0), slint::Color::from_rgb_u8(255, 255, 255));
    assert!(pixels.iter().any(|p| p.g < 60), "nothing was drawn");
    assert!(pixels.iter().all(|p| p.r == p.g && p.g == p.b));
}

/// Red, green and blue at the left edge of the E's stem.
fn edge(ink: slint::Color, smoothing: TextSmoothing) -> Rgb8Pixel {
    set_text_smoothing(smoothing);
    let pixels = draw(ink);
    let row = &pixels[12 * WIDTH..13 * WIDTH];
    *row.iter().find(|p| p.r > 10 || p.g > 10 || p.b > 10).unwrap()
}

#[test]
fn text_is_grey_unless_asked_otherwise() {
    let p = edge(slint::Color::from_rgb_u8(255, 255, 255), TextSmoothing::default());
    assert!(p.r == p.g && p.g == p.b, "{p:?}");
}

#[test]
fn on_an_lcd_the_stripe_nearest_the_letter_is_brightest() {
    let p = edge(slint::Color::from_rgb_u8(255, 255, 255), TextSmoothing::Rgb);
    assert!(p.b > p.r, "{p:?}");
}

#[test]
fn the_stripes_can_be_the_other_way_round() {
    let p = edge(slint::Color::from_rgb_u8(255, 255, 255), TextSmoothing::Bgr);
    assert!(p.r > p.b, "{p:?}");
}

#[test]
fn stripes_keep_the_colour_of_the_text() {
    let p = edge(slint::Color::from_rgb_u8(0, 255, 0), TextSmoothing::Rgb);
    assert!(p.g > 0 && p.r == 0 && p.b == 0, "{p:?}");
}

/// Cutting the edge off a letter would take from one stripe more than from another.
fn all_stripes_get_as_much(left: f32) {
    set_text_smoothing(TextSmoothing::Rgb);
    let pixels = draw_at(left, slint::Color::from_rgb_u8(255, 255, 255), slint::Color::from_rgb_u8(0, 0, 0));
    let sum = |stripe: fn(&Rgb8Pixel) -> u8| pixels.iter().map(|p| i64::from(stripe(p))).sum::<i64>();
    let (r, g, b) = (sum(|p| p.r), sum(|p| p.g), sum(|p| p.b));
    assert!((r - g).abs() < g / 50 && (b - g).abs() < g / 50, "{left}: {r} {g} {b}");
}

#[test]
fn no_edge_is_cut_off() {
    all_stripes_get_as_much(4.0);
}

#[test]
fn no_edge_is_cut_off_a_quarter_pixel_on() {
    all_stripes_get_as_much(4.25);
}

#[test]
fn no_edge_is_cut_off_half_a_pixel_on() {
    all_stripes_get_as_much(4.5);
}

#[test]
fn no_edge_is_cut_off_three_quarters_on() {
    all_stripes_get_as_much(4.75);
}
