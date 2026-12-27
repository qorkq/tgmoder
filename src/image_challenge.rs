//! Original vector drawings for "match the picture to an emoji". Only the
//! rendered PNG leaves the bot, without an object name or correct option.
use rand::{Rng, seq::SliceRandom};
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Rect, Transform};

const EMOJI: [&str; 8] = ["☀️", "🍎", "🌲", "🎈", "⭐", "🌸", "🍄", "☁️"];

fn color(rgb: u32) -> Color {
    Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
}

struct Drawing {
    image: Pixmap,
    transform: Transform,
}
impl Drawing {
    fn path(&mut self, path: &Path, rgb: u32) {
        let mut paint = Paint::default();
        paint.set_color(color(rgb));
        self.image
            .fill_path(path, &paint, FillRule::Winding, self.transform, None);
    }

    fn circle(&mut self, x: f32, y: f32, r: f32, rgb: u32) {
        self.path(&PathBuilder::from_circle(x, y, r).unwrap(), rgb);
    }

    fn oval(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: u32) {
        self.path(
            &PathBuilder::from_oval(Rect::from_xywh(x - w / 2., y - h / 2., w, h).unwrap())
                .unwrap(),
            rgb,
        );
    }

    fn polygon(&mut self, points: &[(f32, f32)], rgb: u32) {
        let mut path = PathBuilder::new();
        path.move_to(points[0].0, points[0].1);
        for (x, y) in &points[1..] {
            path.line_to(*x, *y);
        }
        path.close();
        self.path(&path.finish().unwrap(), rgb);
    }

    fn object(&mut self, kind: usize) {
        use std::f32::consts::TAU;
        match kind {
            0 => {
                for i in 0..12 {
                    let a = i as f32 * TAU / 12.;
                    let ray = |angle: f32, r: f32| (180. + angle.cos() * r, 120. + angle.sin() * r);
                    self.polygon(
                        &[ray(a - 0.13, 61.), ray(a, 89.), ray(a + 0.13, 61.)],
                        0xffad29,
                    );
                }
                self.circle(180., 120., 55., 0xff9920);
                self.circle(180., 116., 52., 0xffcf37);
                self.oval(163., 88., 25., 10., 0xffe990);
            }
            1 => {
                self.polygon(
                    &[(173., 83.), (187., 83.), (195., 45.), (184., 40.)],
                    0x773c2d,
                );
                self.oval(157., 57., 49., 24., 0x35a961);
                self.oval(158., 131., 82., 122., 0xdc3449);
                self.oval(201., 131., 84., 122., 0xed4357);
                self.oval(157., 121., 76., 99., 0xf65358);
                self.oval(140., 101., 12., 25., 0xffb1a6);
            }
            2 => {
                self.polygon(
                    &[(168., 167.), (192., 167.), (192., 203.), (168., 203.)],
                    0x97502b,
                );
                for (y, r, t) in [
                    (180., 73., 0x107751),
                    (144., 59., 0x1e9862),
                    (109., 47., 0x35ba75),
                ] {
                    self.polygon(&[(180., y - 76.), (180. + r, y), (180. - r, y)], t);
                }
                self.polygon(&[(180., 33.), (180., 109.), (133., 109.)], 0x60ce83);
            }
            3 => {
                self.polygon(
                    &[
                        (179., 145.),
                        (183., 144.),
                        (190., 170.),
                        (177., 194.),
                        (183., 214.),
                        (179., 215.),
                        (173., 193.),
                        (186., 169.),
                    ],
                    0x566986,
                );
                self.polygon(&[(180., 139.), (170., 157.), (190., 157.)], 0xc43473);
                self.oval(180., 92., 104., 123., 0xe33d75);
                self.oval(178., 86., 97., 110., 0xff5182);
                self.oval(154., 62., 13., 24., 0xffc7cf);
            }
            4 => {
                let star = (0..10)
                    .map(|i| {
                        let a = (i as f32 / 10. - 0.25) * TAU;
                        let r = if i % 2 == 0 { 86. } else { 42. };
                        (180. + a.cos() * r, 124. + a.sin() * r)
                    })
                    .collect::<Vec<_>>();
                self.polygon(&star, 0xffac20);
                let top = star.iter().map(|(x, y)| (*x, *y - 7.)).collect::<Vec<_>>();
                self.polygon(&top, 0xffcf3a);
                self.polygon(&[(180., 37.), (180., 119.), (155., 84.)], 0xffed91);
            }
            5 => {
                for i in 0..6 {
                    let a = i as f32 * TAU / 6.;
                    self.circle(180. + a.cos() * 46., 120. + a.sin() * 46., 34., 0xf66c9f);
                    self.circle(180. + a.cos() * 46., 117. + a.sin() * 46., 30., 0xff95bc);
                }
                self.circle(180., 120., 30., 0xf59a34);
                self.circle(180., 117., 27., 0xffd44a);
            }
            6 => {
                self.oval(180., 158., 68., 91., 0xdfba8e);
                self.oval(176., 155., 60., 87., 0xffe4bc);
                let mut cap = PathBuilder::new();
                cap.move_to(94., 133.);
                cap.cubic_to(101., 6., 259., 6., 266., 133.);
                cap.cubic_to(243., 148., 117., 148., 94., 133.);
                cap.close();
                self.path(&cap.finish().unwrap(), 0xe64140);
                for (x, y, r) in [
                    (137., 102., 14.),
                    (184., 63., 15.),
                    (219., 110., 12.),
                    (170., 124., 8.),
                ] {
                    self.circle(x, y, r, 0xfff8ee);
                }
            }
            _ => {
                for (x, y, r) in [(130., 134., 37.), (171., 108., 48.), (217., 126., 45.)] {
                    self.circle(x, y, r, 0x709ade);
                }
                self.oval(176., 147., 148., 58., 0x709ade);
                for (x, y, r) in [(130., 127., 36.), (171., 101., 47.), (217., 119., 44.)] {
                    self.circle(x, y, r, 0xffffff);
                }
                self.oval(176., 140., 145., 51., 0xffffff);
            }
        }
    }
}

fn draw(kind: usize) -> Vec<u8> {
    let mut rng = rand::rng();
    let mut drawing = Drawing {
        image: Pixmap::new(360, 240).unwrap(),
        transform: Transform::identity(),
    };
    drawing.image.fill(color(0xe4efff));
    for _ in 0..52 {
        drawing.circle(
            rng.random_range(4.0..356.),
            rng.random_range(4.0..236.),
            rng.random_range(1.0..3.),
            0xc6dcfa,
        );
    }
    drawing.oval(180., 213., 113., 10., 0xc4d8f4);
    let angle = rng.random_range(-11.0..11.);
    drawing.transform = Transform::from_rotate_at(angle, 180., 120.)
        .post_translate(rng.random_range(-19.0..19.), 0.);
    drawing.object(kind);
    drawing.image.encode_png().expect("fixed size RGB image")
}

pub fn generate() -> (Vec<u8>, Vec<String>, usize) {
    let mut kinds = (0..EMOJI.len()).collect::<Vec<_>>();
    kinds.shuffle(&mut rand::rng());
    kinds.truncate(4);
    let correct = rand::rng().random_range(0..kinds.len());
    let image = draw(kinds[correct]);
    let answers = kinds.into_iter().map(|i| EMOJI[i].to_owned()).collect();
    (image, answers, correct)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pictures_are_real_pngs_with_distinct_options() {
        for n in 0..EMOJI.len() {
            let bytes = draw(n);
            let pic = Pixmap::decode_png(&bytes).unwrap();
            assert_eq!((pic.width(), pic.height()), (360, 240));
            assert_ne!(pic.pixel(180, 120), pic.pixel(0, 0));
        }
        let (_, mut choices, correct) = generate();
        assert!(correct < 4);
        choices.sort();
        choices.dedup();
        assert_eq!(choices.len(), 4);
    }
}
