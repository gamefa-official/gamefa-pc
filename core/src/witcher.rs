//! Gamefa (owner 2026-12-24, support #1527, #1528, #1559, #1563: "in The Witcher 3 these translated too; the subtitle falls on the
//! answers"): what The Witcher 3 writes outside its subtitles. The glossary's and the quest log's pages (a character, a beast, a book, a
//! quest's story), a note opened in the world, and the answers Geralt may give, yellow on the right of a talk. Told by the picture itself
//! (a page is dark, the answers are the one yellow with a black edge), read once they stand still by the same machinery as Resident Evil's
//! files (papers.rs). Measured on seven pictures of players, at 16:9.

use crate::doctext::Block;
use crate::ocr::Word;
use crate::papers::{Found, Kind, Line, letters, line_of, lines, lum, paragraphs_by};

/// Everything a page has to say, its "Back" too.
pub const PAGE: (f64, f64, f64, f64) = (0.31, 0.12, 0.66, 0.855);
/// Where the answers are written.
pub const ANSWERS: (f64, f64, f64, f64) = (0.60, 0.50, 0.385, 0.33);
/// They begin right of here; what is said, centred, never does.
pub const LIST: f64 = 0.603;

/// The menus and a note darken all of the picture: hardly any world is left (the median of a page's picture is 4 to 14, a talk's 105).
fn dark(rgba: &[u8], fw: u32, fh: u32) -> bool {
    let mut v: Vec<i32> = Vec::with_capacity(32 * 18);
    for j in 0..18u32 {
        for i in 0..32u32 {
            v.push(lum(rgba, (((j * 2 + 1) * fh / 36 * fw + (i * 2 + 1) * fw / 64) * 4) as usize));
        }
    }
    v.sort_unstable();
    v[v.len() / 2] <= 30 && v[v.len() * 8 / 10] <= 58
}

/// A page's writing by its rows, to know it again; none where there is too little of it.
fn page_rows(rgba: &[u8], fw: u32, fh: u32) -> Option<Vec<u16>> {
    let (x, y, w, h) = PAGE;
    let (x0, x1, y0, y1) = ((x * fw as f64) as u32, ((x + w) * fw as f64) as u32, (y * fh as f64) as u32, ((y + h) * fh as f64) as u32);
    let rows: Vec<u16> = (y0..y1.min(fh)).step_by(2).map(|y| (x0..x1.min(fw)).step_by(2).filter(|&x| lum(rgba, ((y * fw + x) * 4) as usize) >= 120).count() as u16).collect();
    // (the shortest note: a title, a line and "Back")
    (rows.iter().filter(|&&n| n >= 6).count() * 100 >= rows.len() * 5).then_some(rows)
}

/// The answers' yellow, a black edge beside it: the grass and the lamps of the world have no such edge. [pale]: as a picture with its
/// colours washed out has it (HDR, #1744).
fn yellow(rgba: &[u8], fw: u32, x: u32, y: u32, edge: u32, pale: bool) -> bool {
    let i = ((y * fw + x) * 4) as usize;
    let (r, g, b) = (rgba[i] as i32, rgba[i + 1] as i32, rgba[i + 2] as i32);
    let far = if pale { (45, 40) } else { (70, 45) };
    r >= 120
        && g >= 95
        && r - b >= far.0
        && g - b >= far.1
        && (-5..=80).contains(&(r - g))
        && (1..=edge).any(|d| (x >= d && lum(rgba, i - 4 * d as usize) <= 48) || (x + d < fw && lum(rgba, i + 4 * d as usize) <= 48))
}

/// The answers' rows, to know them again; none where there are none.
fn answer_rows(rgba: &[u8], fw: u32, fh: u32, pale: bool) -> Option<Vec<u16>> {
    let (x, y, w, h) = ANSWERS;
    let (x0, x1, y0, y1) = ((x * fw as f64) as u32, ((x + w) * fw as f64) as u32, (y * fh as f64) as u32, ((y + h) * fh as f64) as u32);
    let edge = (fw as f64 / 480.0).round().max(2.0) as u32;
    let rows: Vec<u16> = (y0..y1.min(fh)).step_by(2).map(|y| (x0..x1.min(fw)).step_by(2).filter(|&x| yellow(rgba, fw, x, y, edge, pale)).count() as u16).collect();
    // ("I'll try.", the shortest: five rows or more with writing on them, right under each other)
    let mut run = 0;
    let written = rows.iter().any(|&n| {
        run = if n >= 3 { run + 1 } else { 0 };
        run >= 4
    });
    written.then_some(rows)
}

/// What the picture may be: a page (true) or a talk's answers (false), and its rows.
pub fn look(rgba: &[u8], fw: u32, fh: u32) -> Option<(bool, Vec<u16>)> {
    // (F257, #1744: a talk in the dark, night all round Geralt, is as dark as a page and was taken for one, his answers never read.
    // No page has the answers' yellow in their place: they come first; pale ones only where there is no page)
    if let Some(r) = answer_rows(rgba, fw, fh, false) {
        return Some((false, r));
    }
    if dark(rgba, fw, fh) {
        if let Some(r) = page_rows(rgba, fw, fh) {
            return Some((true, r));
        }
    }
    answer_rows(rgba, fw, fh, true).map(|r| (false, r))
}

/// The answers' lines (only their words are given here: ocr::choices), top to bottom, each one an answer.
pub fn answers(words: Vec<Word>, fw: u32, fh: u32) -> Found {
    // (F262: some readers' boxes reach from line to line: 0.046 at 720p, and that answer was dropped)
    let ls: Vec<Line> = lines(words).iter().map(|l| line_of(l, fw, fh)).filter(|l| (0.012..0.058).contains(&l.h)).collect();
    let mut out: Vec<Block> = Vec::new();
    for l in ls {
        // (the mark before the one chosen, and a letter it may be read as)
        let t = l.text.trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '"' | '\'' | '(' | '[' | '…' | '.')).trim();
        if l.x0 < 0.66 && letters(t) >= 2 {
            out.push(Block { cells: vec![t.to_string()], top: l.top, bottom: l.bottom, title: false });
        }
    }
    (!out.is_empty()).then_some((Kind::Answers, out))
}

/// A column's lines (a letter alone is of a picture).
fn column(ws: Vec<Word>, fw: u32, fh: u32) -> Vec<Line> {
    crate::papers::column(ws, fw, fh).into_iter().filter(|l| letters(&l.text) >= 2 || l.text.chars().any(|c| c.is_ascii_digit())).collect()
}

/// Lines as their paragraphs: an empty line between them. (The player can make these letters larger: by the lines' own distance.)
fn paragraphs(ls: Vec<Line>, fh: u32) -> Vec<Block> {
    let next = ls.windows(2).map(|w| w[1].top.saturating_sub(w[0].top) as f64 / fh as f64).fold(1.0, f64::min);
    paragraphs_by(ls, fh, Some(1.5 * next.clamp(0.0225, 0.032)))
}

/// A page's words (frame pixels) as what it says; `None`: some other menu.
pub fn page(words: Vec<Word>, fw: u32, fh: u32) -> Found {
    let (x, y) = (|v: u32| v as f64 / fw as f64, |v: u32| v as f64 / fh as f64);
    let within = |x0: f64, x1: f64, y0: f64, y1: f64| -> Vec<Word> {
        words.iter().filter(|q| x(q.rect.0) >= x0 && x(q.rect.0 + q.rect.2) <= x1 && y(q.rect.1) >= y0 && y(q.rect.1 + q.rect.3) <= y1).cloned().collect()
    };
    let row = |ws: Vec<Word>| -> Vec<Line> { lines(ws).iter().map(|l| line_of(l, fw, fh)).collect() };
    let caps = |t: &str| letters(t) >= 3 && !t.chars().any(char::is_lowercase);
    let back = |y0: f64, y1: f64| row(within(0.40, 0.66, y0, y1)).iter().any(|l| l.text.to_lowercase().contains("back"));
    let titled = |t: Option<Line>, body: Vec<Block>| {
        let mut out: Vec<Block> = t.into_iter().map(|t| Block { cells: vec![t.text], top: t.top, bottom: t.bottom, title: true }).collect();
        out.extend(body);
        out
    };
    let long = |b: &[Block]| b.iter().map(|b| letters(&b.cells[0])).sum::<usize>();
    if back(0.92, 0.98) {
        // (a book's lines begin at 0.404 and run on past 0.66 without a gap, where the column on the right begins on the other pages)
        let runs_on = |l: &Vec<Word>| {
            let end = |w: &Word| x(w.rect.0 + w.rect.2);
            (0.394..0.416).contains(&x(l[0].rect.0)) && l.windows(2).take_while(|w| x(w[1].rect.0) - end(&w[0]) < 0.018).last().is_some_and(|w| end(&w[1]) > 0.675)
        };
        let book = lines(within(0.39, 0.81, 0.255, 0.925)).iter().any(runs_on);
        // (the column on the right: a character, a beast, a quest's story)
        let right = if book { Vec::new() } else { column(within(0.655, 0.965, 0.19, 0.925), fw, fh) };
        if right.len() >= 2 && (0.660..0.690).contains(&right[0].x0) {
            let mut right = right;
            let mut head = caps(&right[0].text).then(|| right.remove(0));
            // (a quest: its name and what is to be done now stand in the middle)
            let mut now = Vec::new();
            if head.is_none() {
                head = row(within(0.39, 0.66, 0.155, 0.19)).into_iter().find(|l| caps(&l.text));
                if head.is_some() {
                    now = paragraphs(column(within(0.385, 0.655, 0.265, 0.80), fw, fh), fh).into_iter().take(1).collect();
                }
            }
            let mut body = paragraphs(right, fh);
            uncut(&mut body, fh);
            return (long(&body) >= 30).then(|| {
                now.extend(body);
                (Kind::Story, titled(head, now))
            });
        }
        // (a book: its text begins at 0.404, its name over it)
        let mut text = column(within(0.39, 0.81, 0.21, 0.925), fw, fh);
        if text.len() >= 2 && (0.394..0.416).contains(&text[0].x0) && caps(&text[0].text) {
            let head = text.remove(0);
            let mut body = paragraphs(text, fh);
            uncut(&mut body, fh);
            let kind = if long(&body) > 620 { Kind::LongBook } else { Kind::Book };
            return (long(&body) >= 12).then(|| (kind, titled(Some(head), body)));
        }
        return None;
    }
    // (a note opened in the world: a frame in the middle, its name centred at 0.496, "Back" at its foot)
    if back(0.72, 0.85) {
        let head = row(within(0.32, 0.675, 0.13, 0.30)).into_iter().find(|l| ((l.x0 + l.x1) / 2.0 - 0.496).abs() < 0.02 && caps(&l.text) && l.x1 - l.x0 > 0.02)?;
        let mut body = paragraphs(column(within(0.32, 0.675, y(head.bottom) + 0.01, 0.765), fw, fh), fh);
        uncut(&mut body, fh);
        return (long(&body) >= 8).then(|| (Kind::Note, titled(Some(head), body)));
    }
    None
}

/// A page that scrolls: a paragraph begun above it, or going on under it, waits until all of it is seen (each piece would be a new text).
fn uncut(body: &mut Vec<Block>, fh: u32) {
    let ends = |b: &Block| b.cells[0].trim_end_matches(['"', '”', '’', '\'', ')']).ends_with(['.', '!', '?', ':', '…', ',', ';']);
    if body.len() > 1 && body[0].top as f64 <= 0.235 * fh as f64 && body[0].cells[0].starts_with(char::is_lowercase) {
        body.remove(0);
    }
    if body.len() > 1 && body.last().is_some_and(|b| b.bottom as f64 >= 0.865 * fh as f64 && !ends(b)) {
        body.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::papers::Papers;
    use std::time::{Duration, Instant};

    /// A line's words at 1920x1080, spread over its measured width (parts of the picture).
    fn line(t: &str, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<Word> {
        let n = t.chars().count() as f64;
        let mut at = 0.0;
        t.split(' ')
            .map(|w| {
                let len = w.chars().count() as f64;
                let x = x0 + (x1 - x0) * at / n;
                at += len + 1.0;
                Word { text: w.into(), rect: ((x * 1920.0) as u32, (y0 * 1080.0) as u32, ((x1 - x0) * len / n * 1920.0) as u32, ((y1 - y0) * 1080.0) as u32), line: 0 }
            })
            .collect()
    }

    fn column_of(ls: &[(&str, f64, f64)], x0: f64) -> Vec<Word> {
        ls.iter().flat_map(|&(t, x1, y)| line(t, x0, x1, y, y + 0.022)).collect()
    }

    fn said(b: &[Block]) -> Vec<&str> {
        b.iter().map(|b| b.cells[0].as_str()).collect()
    }

    /// F227 (#1527, #1528): a character's page, its text down the right by its paragraphs; the Persian over the figure in the middle.
    #[test]
    fn f227_a_character() {
        let mut w = line("ANNA STRENGER", 0.670, 0.750, 0.226, 0.247);
        w.extend(column_of(
            &[
                ("Geralt did not meet Anna Strenger, the Bloody Baron's wife,", 0.952, 0.268),
                ("when he visited Crow's Perch. Some time before his arrival", 0.950, 0.292),
                ("along with her daughter, Tamara.", 0.820, 0.317),
                ("Geralt did, however, receive a detailed description of the", 0.950, 0.366),
                ("missing woman.", 0.745, 0.390),
            ],
            0.670,
        ));
        w.extend(line("Back", 0.501, 0.521, 0.936, 0.958));
        let (k, b) = page(w.clone(), 1920, 1080).unwrap();
        assert_eq!(k, Kind::Story);
        assert_eq!(
            said(&b),
            [
                "ANNA STRENGER",
                "Geralt did not meet Anna Strenger, the Bloody Baron's wife, when he visited Crow's Perch. Some time before his arrival along with her daughter, Tamara.",
                "Geralt did, however, receive a detailed description of the missing woman."
            ]
        );
        assert!(b[0].title && !b[1].title);
        let [x, _, wd, _] = k.place(&b, 1080);
        assert!(x > 0.35 && x + wd < 0.66, "neither on the list nor on the English");
        // (the same without the game's "Back": something else)
        w.truncate(w.len() - 1);
        assert!(page(w, 1920, 1080).is_none());
    }

    /// A quest: its name and what is to be done now, then its story; a paragraph cut off at the foot waits.
    #[test]
    fn f227_a_quest() {
        let mut w = line("WANDERING IN THE DARK", 0.407, 0.530, 0.161, 0.182);
        w.extend(line("VELEN", 0.407, 0.434, 0.186, 0.203));
        w.extend(column_of(&[("Continue exploring the ruins and follow the swallow", 0.625, 0.279), ("symbols.", 0.434, 0.305), ("Meet Keira at the entrance to the mage's hideout.", 0.613, 0.343)], 0.394));
        w.extend(column_of(
            &[("Finding Ciri in Velen had proven harder than tracking a", 0.922, 0.206), ("swallow on a rainy day.", 0.79, 0.231), ("Barely had our heroes entered the underground chambers.", 0.92, 0.280), ("The road through the underground was not an easy one", 0.921, 0.886)],
            0.677,
        ));
        w.extend(line("Scroll text Back", 0.466, 0.559, 0.936, 0.958));
        let (k, b) = page(w, 1920, 1080).unwrap();
        assert_eq!(k, Kind::Story);
        assert_eq!(
            said(&b),
            [
                "WANDERING IN THE DARK",
                "Continue exploring the ruins and follow the swallow symbols.",
                "Finding Ciri in Velen had proven harder than tracking a swallow on a rainy day.",
                "Barely had our heroes entered the underground chambers."
            ]
        );
    }

    /// A book: its lines run on over where the other pages' column begins; a long one's Persian over the English.
    #[test]
    fn f227_a_book_and_a_note() {
        let mut w = line("LETTER TO ALEXANDER", 0.404, 0.523, 0.224, 0.246);
        w.extend(column_of(
            &[
                ("Darling,", 0.438, 0.264),
                ("I'm writing because you must be worried that I'm still angry. Silly man, you know", 0.772, 0.315),
                ("full well I never hold a grudge long. I forgive you.", 0.630, 0.340),
                ("Your K", 0.434, 0.591),
            ],
            0.404,
        ));
        w.extend(line("Back", 0.501, 0.521, 0.936, 0.958));
        let (k, b) = page(w.clone(), 1920, 1080).unwrap();
        assert_eq!((k, said(&b)[1], b.len()), (Kind::Book, "Darling,", 4));
        assert!(said(&b)[2].ends_with("you know full well I never hold a grudge long. I forgive you."));
        assert!(k.place(&b, 1080)[0] >= 0.795, "beside the book");
        for i in 0..10 {
            w.extend(line("It's all because of that secretiveness of yours. Is it so strange for me to take an", 0.404, 0.764, 0.36 + i as f64 * 0.0225, 0.382 + i as f64 * 0.0225));
        }
        assert_eq!(page(w, 1920, 1080).unwrap().0, Kind::LongBook);
        let mut w = line("SAGE'S NOTES", 0.463, 0.529, 0.236, 0.257);
        w.extend(column_of(&[("Day 3275. Final conclusions regarding the lamp.", 0.542, 0.296), ("Lara remains silent.", 0.417, 0.542)], 0.329));
        w.extend(line("1/6", 0.663, 0.677, 0.131, 0.152));
        w.extend(line("Back", 0.503, 0.522, 0.782, 0.804));
        let (k, b) = page(w, 1920, 1080).unwrap();
        assert_eq!((k, said(&b)), (Kind::Note, vec!["SAGE'S NOTES", "Day 3275. Final conclusions regarding the lamp.", "Lara remains silent."]));
        assert!(k.whole() && k.place(&b, 1080)[0] > 0.685, "beside the frame");
    }

    fn write(f: &mut [u8], fw: u32, (x0, x1, y0, y1): (u32, u32, u32, u32), c: [u8; 3]) {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * fw + x) * 4) as usize;
                // (strokes two wide, a black edge between them)
                f[i..i + 3].copy_from_slice(if x % 5 < 2 { &c } else { &[8, 8, 8] });
            }
        }
    }

    /// The answers (#1528, #1563): known by their yellow and its black edge; grass, or a white line there, are none.
    #[test]
    fn f227_the_answers() {
        let (fw, fh) = (1280u32, 720u32);
        let world: Vec<u8> = (0..fw * fh).flat_map(|i| if i % 7 < 3 { [150, 140, 60, 255] } else { [96, 110, 70, 255] }).collect();
        assert!(look(&world, fw, fh).is_none());
        let mut f = world.clone();
        write(&mut f, fw, (240, 1040, 582, 602), [235, 235, 235]);
        write(&mut f, fw, (800, 900, 560, 580), [235, 235, 235]);
        assert!(look(&f, fw, fh).is_none(), "a white line");
        write(&mut f, fw, (798, 930, 482, 499), [220, 185, 35]);
        assert!(matches!(look(&f, fw, fh), Some((false, _))));
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut p = Papers::of(true);
        assert_eq!([0, 100, 300, 400].map(|ms| p.look(&f, fw, fh, at(ms))), [Some(false), Some(false), Some(true), Some(false)]);
        assert!(!p.panel, "no page");
        assert_eq!([600, 1200, 1300].map(|ms| p.look(&world, fw, fh, at(ms))), [Some(false), Some(false), None], "F238: three frames");
        // (each one an answer; the mark of the one chosen left out)
        let mut w = line("▸ Be sure to stop by.", 0.612, 0.725, 0.670, 0.700);
        w.extend(line("I'll try.", 0.622, 0.659, 0.713, 0.743));
        let (k, b) = answers(w, 1920, 1080).unwrap();
        assert_eq!((k, said(&b)), (Kind::Answers, vec!["Be sure to stop by.", "I'll try."]));
        let [x, _, wd, _] = k.place(&b, 1080);
        assert!(x + wd <= 0.61 && !k.whole(), "left of them, and the subtitle still read");
    }

    /// F257 (#1744, "the choices are still not translated"): the same answers in the dark, Geralt's light shirt in the middle of a black
    /// picture: answers, no page; a page stays a page.
    #[test]
    fn f257_the_answers_in_the_dark() {
        let (fw, fh) = (1280u32, 720u32);
        let mut f: Vec<u8> = [6, 6, 8, 255].repeat((fw * fh) as usize);
        for y in 330..700u32 {
            for x in 460..700u32 {
                let i = ((y * fw + x) * 4) as usize;
                f[i..i + 3].copy_from_slice(&[170, 165, 150]);
            }
        }
        assert!(dark(&f, fw, fh) && matches!(look(&f, fw, fh), Some((true, _))), "as dark as a page, with light rows in its place");
        write(&mut f, fw, (790, 965, 478, 495), [220, 185, 35]);
        write(&mut f, fw, (790, 1015, 510, 527), [220, 185, 35]);
        assert!(matches!(look(&f, fw, fh), Some((false, _))));
        let mut p = Papers::of(true);
        let t0 = Instant::now();
        assert_eq!([0, 100, 300].map(|ms| p.look(&f, fw, fh, t0 + Duration::from_millis(ms))), [Some(false), Some(false), Some(true)]);
        assert!(!p.panel, "read as answers");
        // (their yellow washed out, as in the player's picture: 243, 236, 169)
        let mut pale: Vec<u8> = [96, 110, 90, 255].repeat((fw * fh) as usize);
        assert!(look(&pale, fw, fh).is_none());
        write(&mut pale, fw, (790, 965, 478, 495), [243, 236, 169]);
        assert!(matches!(look(&pale, fw, fh), Some((false, _))));
        write(&mut pale, fw, (790, 965, 478, 495), [240, 240, 236]);
        assert!(look(&pale, fw, fh).is_none(), "white is none");
        let mut w = line("What's exciting about it?", 0.617, 0.752, 0.655, 0.690);
        w.extend(line("▸ Very. I'm looking for Dandelion.", 0.605, 0.792, 0.700, 0.735));
        assert_eq!(said(&answers(w.clone(), 1920, 1080).unwrap().1), ["What's exciting about it?", "Very. I'm looking for Dandelion."]);
        // (washed out as well, a white line under them)
        let white = line("I always wanted to meet a witcher!", 0.61, 0.80, 0.76, 0.79);
        let mut f: Vec<u8> = [6, 6, 8, 255].repeat(1920 * 1080);
        for (ws, c) in [(&w, [200, 194, 139]), (&white, [235, 235, 235])] {
            for q in ws.iter() {
                write(&mut f, 1920, (q.rect.0, q.rect.0 + q.rect.2, q.rect.1, q.rect.1 + q.rect.3), c);
            }
        }
        w.extend(white);
        crate::ocr::only_yellow(&crate::ocr::Crop { w: 1920, h: 1080, rgba: f }, &mut w);
        assert_eq!(said(&answers(w, 1920, 1080).unwrap().1), ["What's exciting about it?", "Very. I'm looking for Dandelion."]);
    }

    /// F262 (#1759, "only the yellow ones are translated, the white ones not"): the white answers of the list too, over and under the
    /// yellow ones, with the mark before the one chosen or not; what is said below, a white line elsewhere and the world's are none.
    #[test]
    fn f262_the_white_answers_too() {
        let (fw, fh) = (1920u32, 1080u32);
        let (x, y, w, h) = ANSWERS;
        let (yellow, white) = ([228u8, 190, 45], [212u8, 216, 246]);
        // ([high]: how high the reader's boxes are; [cut]: whether it reads the word cut at the crop's edge)
        let read_as = |rows: &[(&str, f64, f64, f64, [u8; 3])], high: f64, cut: bool| -> Vec<String> {
            let mut f: Vec<u8> = [60, 70, 82, 255].repeat((fw * fh) as usize);
            let mut ws: Vec<Word> = Vec::new();
            for (t, x0, x1, top, c) in rows {
                for q in line(t, *x0, *x1, *top, top + high) {
                    write(&mut f, fw, (q.rect.0, q.rect.0 + q.rect.2, q.rect.1, q.rect.1 + q.rect.3), *c);
                    ws.push(q);
                }
            }
            let crop = crate::ocr::Crop::from_frame(&f, fw, fh, x, y, w, h).unwrap();
            let (ox, oy) = ((x * fw as f64) as u32, (y * fh as f64) as u32);
            // (as the reader gives them: in the crop, a word cut at its edge from there on)
            ws.retain(|q| q.rect.0 + if cut { q.rect.2 } else { 0 } > ox);
            for q in ws.iter_mut() {
                q.rect.2 -= ox.saturating_sub(q.rect.0);
                (q.rect.0, q.rect.1) = (q.rect.0.saturating_sub(ox), q.rect.1 - oy);
            }
            crate::ocr::choices(&crop, &mut ws, ((LIST - ANSWERS.0) * fw as f64) as u32);
            for q in ws.iter_mut() {
                (q.rect.0, q.rect.1) = (q.rect.0 + ox, q.rect.1 + oy);
            }
            answers(ws, fw, fh).map_or(Vec::new(), |(_, b)| said(&b).iter().map(|s| s.to_string()).collect())
        };
        let read = |rows: &[(&str, f64, f64, f64, [u8; 3])]| -> Vec<String> {
            let all: Vec<Vec<String>> = [(0.030, true), (0.030, false), (0.019, true), (0.019, false), (0.046, true)].iter().map(|(h, c)| read_as(rows, *h, *c)).collect();
            assert!(all.iter().all(|a| *a == all[0]), "{all:?}");
            all[0].clone()
        };
        let said_below = ("Not in those words... But I do agree with the statement overall.", 0.317, 0.686, 0.80, white);
        // (the player's picture)
        let menge = [("▸ I doubt Menge will say anything willingly.", 0.612, 0.850, 0.664, yellow), ("While you sit here twiddling your thumbs?", 0.626, 0.855, 0.709, white), said_below];
        assert_eq!(read(&menge), ["I doubt Menge will say anything willingly.", "While you sit here twiddling your thumbs?"]);
        // (the white ones over the yellow one, one of them chosen; four of them)
        let four = [
            ("Who are you?", 0.626, 0.700, 0.619, white),
            ("▸ Tell me about the baron.", 0.612, 0.760, 0.664, white),
            ("Let's go.", 0.626, 0.670, 0.709, yellow),
            ("Farewell.", 0.626, 0.675, 0.754, white),
        ];
        assert_eq!(read(&four), ["Who are you?", "Tell me about the baron.", "Let's go.", "Farewell."]);
        // (what is said, right under the list: a word of it may begin just where the answers do)
        for x0 in [0.28, 0.285, 0.29, 0.295, 0.30, 0.305, 0.31, 0.315, 0.32, 0.325] {
            let near_it = ("Not in those words... But I do agree with the statement overall.", x0, 1.0 - x0, 0.80, white);
            assert_eq!(read(&[("Farewell.", 0.626, 0.675, 0.754, yellow), near_it]), ["Farewell."], "{x0}");
        }
        // (none of the list: another place, too far under it, the end of what is said)
        let others = [("Farewell.", 0.626, 0.675, 0.620, yellow), ("Quest updated", 0.800, 0.900, 0.665, white), ("Skip", 0.626, 0.650, 0.780, white), ("And then he left me all alone in the dark.", 0.30, 0.70, 0.665, white)];
        assert_eq!(read(&others), ["Farewell."]);
        assert!(read(&[said_below, ("Who are you?", 0.626, 0.700, 0.619, white)]).is_empty(), "no yellow one: no list");
    }

    /// F238 (#1630, "Geralt's choices come late and their Persian comes and goes"): a reading that missed them, or one of them, takes
    /// nothing away until a second one says so; the same ones a letter or a pixel off stay as they are; other ones come at once.
    #[test]
    fn f238_the_answers_do_not_come_and_go() {
        let b = |t: &str, top: u32| Block { cells: vec![t.into()], top, bottom: top + 24, title: false };
        let two = vec![b("Be sure to stop by.", 724), b("I'll try to find her.", 770)];
        let mut p = Papers::of(true);
        let t0 = Instant::now();
        let mut read = |found: Found| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(found).unwrap();
            p.rx = Some(rx);
            p.come(t0);
            p.blocks.clone()
        };
        let answers = |v: &[Block]| Some((Kind::Answers, v.to_vec()));
        assert_eq!(read(answers(&two)), two);
        assert_eq!(read(answers(&[b("Be sure to stop hy.", 725), b("I'll try to find her.", 769)])), two, "the same, a letter and a pixel off");
        assert_eq!(read(None), two, "missed once");
        assert_eq!(read(answers(&two)), two);
        assert_eq!(read(answers(&two[..1])), two, "one of them missed once");
        assert_eq!(read(answers(&two[..1])), two[..1], "and again: it is gone");
        let other = vec![b("What happened here?", 724), b("Farewell.", 770)];
        assert_eq!(read(answers(&other)), other, "others: at once");
        assert_eq!(read(None), other);
        assert!(read(None).is_empty(), "missed twice");
    }

    /// F238: over a world that moves the answers are never still: read all the same after a while, and not at every frame.
    #[test]
    fn f238_the_answers_over_a_moving_world() {
        let (fw, fh) = (1280u32, 720u32);
        let frame = |n: u32| {
            let mut f: Vec<u8> = [96, 110, 70, 255].repeat((fw * fh) as usize);
            write(&mut f, fw, (798, 930, 482, 499), [220, 185, 35]);
            write(&mut f, fw, (980, 1200, 380 + 30 * (n % 5), 380 + 30 * (n % 5) + 17), [220, 185, 35]);
            f
        };
        let mut p = Papers::of(true);
        let t0 = Instant::now();
        let read: Vec<u32> = (0..20).filter(|n| p.look(&frame(*n), fw, fh, t0 + Duration::from_millis(*n as u64 * 200)) == Some(true)).collect();
        assert_eq!(read, [6, 12, 18]);
    }

    /// A long list of answers comes down into the subtitles' place: it is no part of what is said (#1563: "… to the dogs. What did
    /// Anna say?").
    #[test]
    fn f227_the_answers_are_no_subtitle() {
        let mut f: Vec<u8> = [60, 50, 45, 255].repeat(1000 * 100);
        write(&mut f, 1000, (100, 700, 50, 68), [240, 240, 240]);
        write(&mut f, 1000, (620, 900, 8, 26), [220, 185, 35]);
        let crop = crate::ocr::Crop { w: 1000, h: 100, rgba: f };
        let w = |t: &str, x: u32, y: u32, wd: u32| Word { text: t.into(), rect: (x, y, wd, 18), line: 0 };
        let all = vec![w("What", 620, 8, 80), w("happened?", 710, 8, 190), w("to", 100, 50, 60), w("the", 170, 50, 100), w("dogs.", 280, 50, 300)];
        let keep = |yellow: bool| {
            let mut ws = all.clone();
            crate::ocr::keep_yellow(Some(&crop), &mut ws, yellow);
            ws.iter().map(|w| w.text.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!((keep(false).as_str(), keep(true).as_str()), ("to the dogs.", "What happened?"));
    }
}
