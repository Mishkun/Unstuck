//! Rune rendering of the project mark in its 20×20 view box.
use crate::graphite::{paint, SECONDARY};
use icu_normalizer::ComposingNormalizer;
use rune::{el, El, Path, Shape};
use std::f64::consts::{PI, TAU};

fn project_seed(path: &str) -> Option<u32> {
    let relative = path
        .strip_prefix("projects/")
        .or_else(|| path.strip_prefix(".archived/"))
        .unwrap_or(path);
    let relative = ComposingNormalizer::new_nfc().normalize(relative);
    if relative
        .split('/')
        .any(|part| matches!(part, "" | "." | ".."))
        || relative
            .bytes()
            .any(|byte| matches!(byte, 0..=31 | b'\\' | b'#'))
    {
        return None;
    }
    Some(
        b"projects/"
            .iter()
            .copied()
            .chain(relative.bytes())
            .fold(0x811c9dc5u32, |hash, byte| {
                (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
            }),
    )
}

#[derive(Clone, Copy)]
enum Family {
    Pinwheel,
    Target,
    Petals,
    Polygon,
    Rays,
    Orbit,
    BrokenRing,
    SplitDisc,
}

impl Family {
    // The order is part of the shared seed-to-shape contract.
    const ALL: [Self; 8] = [
        Self::Pinwheel,
        Self::Target,
        Self::Petals,
        Self::Polygon,
        Self::Rays,
        Self::Orbit,
        Self::BrokenRing,
        Self::SplitDisc,
    ];
}

#[derive(Clone, Copy)]
struct Identity {
    family: Family,
    detail: usize,
    center: usize,
    rotation: u32,
}

impl From<u32> for Identity {
    fn from(seed: u32) -> Self {
        Self {
            family: Family::ALL[((seed ^ (seed >> 10)) & 7) as usize],
            detail: ((seed >> 5) & 7) as usize,
            center: ((seed >> 9) & 3) as usize,
            rotation: (seed >> 13) & 7,
        }
    }
}

/// Decorative companion to a project name. The project path stays a routing key
/// everywhere else; only the artwork uses its active, NFC-normalized equivalent.
pub(crate) fn project_glyph(path: &str) -> Option<El> {
    let size = 13_f32;
    let identity = Identity::from(project_seed(path)?);
    let path = geometry(identity).into_iter().fold(Path::new(), |path, contour| {
        let points = contour
            .into_iter()
            .map(|point| point.map(|coordinate| (coordinate * f64::from(size) / 20.) as f32))
            .collect::<Vec<_>>();
        path.polygon(points)
    });
    // Counter-wound contours cut holes; overlapping contours of the same
    // winding merge the orbit nodes and fill parts of the split disc.
    let shape = Shape::new().fill_path(&path, paint(SECONDARY));
    Some(el().size(size, size).min_w(size).pixel_snap(false).shape(shape))
}

type Point = [f64; 2];

const CENTER: Point = [10., 10.];

fn geometry(
    Identity {
        family,
        detail,
        center,
        rotation,
    }: Identity,
) -> Vec<Vec<Point>> {
    let rotation = f64::from(rotation) * PI / 8.;
    let angle = |index, count| direction(index, count, rotation);
    let mut contours = Vec::new();

    match family {
        Family::Pinwheel => {
            let count = 3 + detail % 4;
            let pitch = TAU / count as f64;
            for index in 0..count {
                let direction = rotation + index as f64 * pitch;
                contours.push(vec![
                    CENTER,
                    point(8.9, direction - 0.23 * pitch),
                    point(8.6, direction + 0.10 * pitch),
                    point(7.2, direction + 0.20 * pitch),
                    point(5.5, direction + 0.16 * pitch),
                    point(5.0, direction + 0.31 * pitch),
                ]);
            }
        }
        Family::Target => {
            // Long edges and short chamfers echo the tray corners.
            contours.push(chamfered_square(8.1, 3.8));
            contours.push(hole(chamfered_square(6.5, 3.1)));
            match center {
                0 => contours.push(polygon(4, 3.4, PI / 4., CENTER)),
                1 => {
                    contours.push(chamfered_square(4.45, 2.4));
                    contours.push(hole(chamfered_square(3.15, 1.7)));
                    contours.push(polygon(4, 1.4, PI / 4., CENTER));
                }
                2 => {
                    contours.push(chamfered_square(4.75, 2.25));
                    contours.push(hole(chamfered_square(2.7, 1.25)));
                }
                _ => contours.push(polygon(4, 5.65, PI / 4., CENTER)),
            }
        }
        Family::Petals => {
            let (count, radius) =
                [(3, 3.7), (4, 3.7), (5, 2.9), (6, 2.9), (8, 2.2)][detail % 5];
            for index in 0..count {
                let direction = angle(index, count);
                let origin = point(8.9 - radius, direction);
                contours.push(vec![
                    offset_point(origin, radius, direction, 0.),
                    offset_point(origin, radius * 0.83, direction + PI / 2., 0.),
                    offset_point(origin, radius * 1.02, direction + PI, 0.),
                    offset_point(origin, radius * 0.83, direction + 1.5 * PI, 0.),
                ]);
            }
        }
        Family::Polygon => {
            contours.extend(octagonal_ring(9., 7.5, PI / 8.));
            contours.push(polygon(3 + detail % 4, 5.9, rotation, CENTER));
        }
        Family::Rays => {
            let count = [6, 8, 10, 12][detail % 4];
            let half_width = if count > 8 { 0.67 } else { 0.91 };
            for index in 0..count {
                let direction = angle(index, count);
                contours.push(vec![
                    offset_point(CENTER, 4.15, direction, -half_width),
                    offset_point(CENTER, 9.15, direction, -half_width),
                    offset_point(CENTER, 8.65, direction, half_width),
                    offset_point(CENTER, 4.15, direction, half_width * 0.78),
                ]);
            }
            contours.push(polygon(4, 2.35, rotation, CENTER));
        }
        Family::Orbit => {
            let count = 1 + detail % 4;
            contours.extend(octagonal_ring(7., 5.35, rotation));
            for index in 0..count {
                let direction = angle(index, count);
                contours.push(polygon(4, 2.65, direction, point(6.3, direction)));
            }
            if center % 2 == 1 {
                contours.push(polygon(4, 1.8, rotation, CENTER));
            }
        }
        Family::BrokenRing => {
            let count = 2 + detail % 3;
            let span = TAU / count as f64 - 0.8;
            let steps = if count == 2 { 4 } else { 2 };
            for index in 0..count {
                let start = angle(index, count);
                let mut outer = facet_points(8.65, start, span, steps);
                let inner = facet_points(5.8, start + 0.09, span - 0.18, steps);
                outer.extend(inner.into_iter().rev());
                contours.push(outer);
            }
            if center % 2 == 1 {
                contours.push(polygon(4, 2.65, rotation + PI / 4., CENTER));
            }
        }
        Family::SplitDisc => {
            let steps = [4, 2, 6, 4][center];
            let span = steps as f64 * PI / 4.;
            let end = rotation + span;
            let mut shell = facet_points(9., rotation, span, steps);
            shell.extend([
                point(4.9, end),
                offset_point(CENTER, 4.9, end, 1.45),
                offset_point(CENTER, 2.3, end, 1.45),
                point(2.3, end),
                CENTER,
            ]);
            contours.extend(octagonal_ring(9., 7.35, rotation));
            contours.push(shell);
            if center == 3 {
                contours.push(polygon(4, 2.3, rotation, point(4.4, rotation - PI / 2.)));
            }
        }
    }
    contours
}

fn direction(index: usize, count: usize, rotation: f64) -> f64 {
    rotation + index as f64 * TAU / count as f64
}

fn point(radius: f64, angle: f64) -> Point {
    offset_point(CENTER, radius, angle, 0.)
}

fn offset_point([x, y]: Point, radius: f64, angle: f64, tangent: f64) -> Point {
    let (sin, cos) = angle.sin_cos();
    [
        x + radius * cos - tangent * sin,
        y + radius * sin + tangent * cos,
    ]
}

fn polygon(count: usize, radius: f64, rotation: f64, origin: Point) -> Vec<Point> {
    (0..count)
        .map(|index| offset_point(origin, radius, direction(index, count, rotation), 0.))
        .collect()
}

fn hole(mut contour: Vec<Point>) -> Vec<Point> {
    contour.reverse();
    contour
}

fn chamfered_square(w: f64, s: f64) -> Vec<Point> {
    [[s, -w], [w, -s], [w, s], [s, w], [-s, w], [-w, s], [-w, -s], [-s, -w]]
        .into_iter()
        .map(|[x, y]| [CENTER[0] + x, CENTER[1] + y])
        .collect()
}

fn octagonal_ring(outer: f64, inner: f64, rotation: f64) -> [Vec<Point>; 2] {
    [
        polygon(8, outer, rotation, CENTER),
        hole(polygon(8, inner, rotation, CENTER)),
    ]
}

fn facet_points(radius: f64, start: f64, span: f64, steps: usize) -> Vec<Point> {
    (0..=steps)
        .map(|index| point(radius, start + index as f64 * span / steps as f64))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_identity_for_a_nested_project() {
        let seed = project_seed("projects/roadmap/café").unwrap();
        assert_eq!(seed, 3328049425);
        assert_eq!(Identity::from(seed).family as u32, 1);
    }

    #[test]
    fn draw_is_equal_for_nfc_and_archive_equivalents() {
        let draw = |path| geometry(Identity::from(project_seed(path).unwrap()));
        assert_eq!(
            draw("projects/roadmap/café"),
            draw(".archived/roadmap/cafe\u{301}")
        );
        assert_ne!(draw("projects/roadmap/café"), draw("projects/Roadmap/café"));
    }

    #[test]
    fn invalid_geometry_inputs_are_omitted() {
        for path in [
            "",
            "/tmp/projects/a",
            "projects/",
            ".archived/",
            "projects//x",
            "projects/a/",
            "projects/./x",
            "projects/a/../x",
            "projects/a\\b",
            "projects/a#b",
            "projects/a\0b",
        ] {
            assert!(project_seed(path).is_none(), "{path}");
        }
    }
}
