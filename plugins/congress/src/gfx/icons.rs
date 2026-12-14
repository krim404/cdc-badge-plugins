//! \file
//! \brief 1-bpp icon bitmaps, row-major, MSB first, rows padded to whole bytes.

/// Edge length of a weather icon in pixels.
pub const WEATHER_ICON_SIZE: i16 = 16;
const SIZE: usize = WEATHER_ICON_SIZE as usize;
const BYTES: usize = SIZE * SIZE / 8;
const NO_CLOUD: usize = usize::MAX;

/// Bell, 7x7, one byte per row.
pub const BELL_7X7: [u8; 7] = [
    0b0001_0000,
    0b0011_1000,
    0b0111_1100,
    0b0111_1100,
    0b0111_1100,
    0b1111_1110,
    0b0001_0000,
];

const BLANK: &str = "................";

/// Cloud shape stamped by `render`.
const CLOUD: [&str; 7] = [
    ".....####.......",
    "....######..##..",
    "...########.###.",
    "..#############.",
    ".##############.",
    ".##############.",
    "..############..",
];

/// \brief Render 16 art rows (`#` = set pixel) plus an optional cloud whose top row is `cloud_row`.
const fn render(cloud_row: usize, rows: [&str; SIZE]) -> [u8; BYTES] {
    let mut out = [0u8; BYTES];
    let mut r = 0;
    while r < SIZE {
        let b = rows[r].as_bytes();
        assert!(b.len() == SIZE);
        let mut c = 0;
        while c < SIZE {
            if b[c] == b'#' {
                out[r * 2 + c / 8] |= 0x80 >> (c % 8);
            }
            c += 1;
        }
        r += 1;
    }
    if cloud_row != NO_CLOUD {
        let mut r = 0;
        while r < CLOUD.len() {
            let b = CLOUD[r].as_bytes();
            let mut c = 0;
            while c < SIZE {
                if b[c] == b'#' {
                    out[(cloud_row + r) * 2 + c / 8] |= 0x80 >> (c % 8);
                }
                c += 1;
            }
            r += 1;
        }
    }
    out
}

const CLEAR_DAY: [u8; BYTES] = render(
    NO_CLOUD,
    [
        "................",
        ".......##.......",
        "..#....##....#..",
        "...#........#...",
        ".....######.....",
        "....########....",
        "....########....",
        ".##.########.##.",
        ".##.########.##.",
        "....########....",
        "....########....",
        ".....######.....",
        "...#........#...",
        "..#....##....#..",
        ".......##.......",
        "................",
    ],
);

const CLEAR_NIGHT: [u8; BYTES] = render(
    NO_CLOUD,
    [
        "................",
        ".....####.......",
        "...#####........",
        "..#####.........",
        "..####..........",
        ".#####..........",
        ".#####.......#..",
        ".#####......###.",
        ".#####.......#..",
        ".######.........",
        "..######......#.",
        "..########..###.",
        "...##########...",
        "....########....",
        ".....#####......",
        "................",
    ],
);

const PARTLY_CLOUDY_DAY: [u8; BYTES] = render(
    NO_CLOUD,
    [
        ".....#..........",
        ".#...#...#......",
        "..#.####.#......",
        "...######.......",
        "##.######.......",
        "...######.......",
        "....####........",
        "........####....",
        "......########..",
        ".....##########.",
        "....############",
        "...#############",
        "...#############",
        "....###########.",
        "................",
        "................",
    ],
);

const PARTLY_CLOUDY_NIGHT: [u8; BYTES] = render(
    NO_CLOUD,
    [
        "................",
        "....####........",
        "...###..........",
        "..###...........",
        "..###...........",
        "...###..........",
        "....####........",
        "........####....",
        "......########..",
        ".....##########.",
        "....############",
        "...#############",
        "...#############",
        "....###########.",
        "................",
        "................",
    ],
);

const CLOUDY: [u8; BYTES] = render(
    4,
    [
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
        "................",
    ],
);

const FOG: [u8; BYTES] = render(
    1,
    [
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        ".##############.",
        BLANK,
        "..###########...",
        BLANK,
        ".##############.",
        BLANK,
        BLANK,
        BLANK,
    ],
);

const WIND: [u8; BYTES] = render(
    NO_CLOUD,
    [
        "................",
        "................",
        "................",
        ".........####...",
        "........#....#..",
        ".............#..",
        "..###########...",
        "................",
        ".##############.",
        "................",
        "...#########....",
        "............#...",
        "............#...",
        "...........#....",
        "........###.....",
        "................",
    ],
);

const RAIN: [u8; BYTES] = render(
    1,
    [
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        "...#..#..#..#...",
        "..#..#..#..#....",
        BLANK,
        "...#..#..#..#...",
        "..#..#..#..#....",
        BLANK,
        BLANK,
    ],
);

const SLEET: [u8; BYTES] = render(
    1,
    [
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        "...#....##..##..",
        "..#.....##..##..",
        BLANK,
        "...#..##..##....",
        "..#...##..##....",
        BLANK,
        BLANK,
    ],
);

const SNOW: [u8; BYTES] = render(
    1,
    [
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        "..#...#...#.....",
        ".###.###.###....",
        "..#...#...#.....",
        BLANK,
        "....#...#...#...",
        "...###.###.###..",
        "....#...#...#...",
        BLANK,
    ],
);

const HAIL: [u8; BYTES] = render(
    1,
    [
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        "..##..##..##....",
        "..##..##..##....",
        BLANK,
        "....##..##..##..",
        "....##..##..##..",
        BLANK,
        BLANK,
    ],
);

const THUNDERSTORM: [u8; BYTES] = render(
    1,
    [
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        BLANK,
        "......####......",
        ".....####.......",
        "....####........",
        "...########.....",
        ".......###......",
        "......###.......",
        ".....##.........",
    ],
);

const UNKNOWN: [u8; BYTES] = render(
    NO_CLOUD,
    [
        "................",
        ".....######.....",
        "....########....",
        "...###....###...",
        "...###....###...",
        "..........###...",
        ".........###....",
        "........###.....",
        ".......###......",
        ".......###......",
        BLANK,
        ".......###......",
        ".......###......",
        BLANK,
        BLANK,
        BLANK,
    ],
);

/// Id of the last `WEATHER_16X16` entry, used for unknown conditions.
pub const WEATHER_FALLBACK_ID: &str = "unknown";

/// Weather icons by brightsky icon id, 16x16, fallback last.
pub const WEATHER_16X16: [(&str, [u8; BYTES]); 13] = [
    ("clear-day", CLEAR_DAY),
    ("clear-night", CLEAR_NIGHT),
    ("partly-cloudy-day", PARTLY_CLOUDY_DAY),
    ("partly-cloudy-night", PARTLY_CLOUDY_NIGHT),
    ("cloudy", CLOUDY),
    ("fog", FOG),
    ("wind", WIND),
    ("rain", RAIN),
    ("sleet", SLEET),
    ("snow", SNOW),
    ("hail", HAIL),
    ("thunderstorm", THUNDERSTORM),
    (WEATHER_FALLBACK_ID, UNKNOWN),
];

fn weather_entry(id: &str) -> &'static (&'static str, [u8; BYTES]) {
    let table = &WEATHER_16X16;
    table
        .iter()
        .find(|(name, _)| *name == id)
        .unwrap_or(&table[table.len() - 1])
}

/// \brief Bitmap for a brightsky icon id, the fallback for unknown ids.
pub fn weather_icon(id: &str) -> &'static [u8; BYTES] {
    &weather_entry(id).1
}

/// \brief `id` when it is a known brightsky icon id, else `WEATHER_FALLBACK_ID`.
pub fn weather_id(id: &str) -> &'static str {
    weather_entry(id).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_distinct_and_nonblank() {
        for (i, (id, bits)) in WEATHER_16X16.iter().enumerate() {
            assert!(bits.iter().any(|&b| b != 0), "{id} blank");
            for (other, ob) in &WEATHER_16X16[i + 1..] {
                assert_ne!(bits, ob, "{id} equals {other}");
            }
        }
    }

    #[test]
    fn unknown_id_falls_back() {
        assert_eq!(weather_icon("nope"), weather_icon(WEATHER_FALLBACK_ID));
        assert_eq!(weather_id("nope"), WEATHER_FALLBACK_ID);
        assert_eq!(weather_id("rain"), "rain");
        assert_eq!(weather_icon("snow"), &SNOW);
    }
}
