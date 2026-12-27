//! Speaker names in front of subtitles ("Dobbs: Not to be annoying, can you fix my leg?"), as GTA VI
//! shows them when its "speaker name" option is on: the name in a colour of its own, then a colon.
//!
//! Only the sentence is translated (and remembered), so the same line finds the same translation
//! with or without the name. The name is written in the target language's letters where it uses the
//! Arabic script (a reviewed name from the downloaded translations first, then the game's known
//! names, then letter by letter), and drawn back in front in the game's colour.

use crate::translate::Segments;

/// The segment colour marking a speaker name: "name:#rrggbb" (always drawn in that colour, also with
/// highlight colours turned off, like the grey of the other speaker's line).
pub const NAME_PREFIX: &str = "name:";

/// A line starting with a speaker name: (name, its colour, the rest). The name must be coloured in the
/// game (a highlighted phrase starting with it): a white "Tip:" or "Note:" is part of the text.
pub fn split<'a>(en: &'a str, phrases: &[(String, String)]) -> Option<(String, String, &'a str)> {
    let Some((tagged, rest)) = crate::ocr::split_name(en) else { return split_lost_colon(en, phrases).or_else(|| split_lost_marks(en, phrases)) };
    // the phrase is the name, or a highlighted run that starts with it. Compared without the colon
    // (and the dots OCR reads next to it): the game colours the name, and its colour may stop before
    // the colon ("Andrew" for "Andrew:"), which as a whole line went to the translator, the colon
    // coming back as a bracket ("أندرو)") and the name uncoloured.
    let name = bare_name(&tagged);
    let word = |w: &str| w.trim_end_matches(|c: char| matches!(c, ':' | '.' | '…' | ',' | ';')).to_string();
    let first = word(name.split_whitespace().next()?);
    let color = phrases
        .iter()
        .find(|(p, _)| {
            // (the phrase's marks made plain too: "Dre’Quan:" against "Dre'Quan", "Bae–Luxe" against "Bae-Luxe")
            let p = crate::ocr::joined_name(p.trim());
            let p = p.as_str();
            p.starts_with(tagged.as_str()) || p.starts_with(name.as_str()) || (p.split_whitespace().next().map(word).as_deref() == Some(first.as_str()) && name.starts_with(word(p).as_str()))
        })?
        .1
        .clone();
    if rest.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return None;
    }
    Some((canonical(&bare_name(&tagged)), color, rest))
}

/// The OCR lost the colon after a coloured name ("Local. What is wrong with you?", "Local What is…":
/// the name, read on its own, is paler than the line): a highlighted phrase at the start that is one
/// of the game's speakers is the name, when the line goes on after it.
fn split_lost_colon<'a>(en: &'a str, phrases: &[(String, String)]) -> Option<(String, String, &'a str)> {
    let plain = crate::ocr::plain_marks(en);
    let (p, color) = phrases.iter().find(|(p, _)| {
        let name = bare_name(p.trim());
        !name.is_empty() && plain.starts_with(name.as_str()) && is_known(&name)
    })?;
    let name = bare_name(p.trim());
    // (by letters, not bytes: a curly apostrophe in `en` is longer than the plain one in `name`)
    let at = en.char_indices().nth(name.chars().count()).map_or(en.len(), |(i, _)| i);
    let after = &en[at..];
    // (the name's end: a dot, a colon or a space, not a longer word "Locally")
    if !after.starts_with(|c: char| c.is_whitespace() || matches!(c, '.' | ':' | '…' | ',')) {
        return None;
    }
    let rest = after.trim_start_matches(|c: char| matches!(c, '.' | ':' | '…' | ',')).trim_start();
    if rest.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return None;
    }
    Some((canonical(&name), color.clone(), rest))
}

/// The game's names made of two parts joined by an apostrophe or a hyphen ("Dre'Quan", "Bae-Luxe"):
/// (the name, its two parts). From the list of speakers, as the game writes them.
static MARKED: std::sync::LazyLock<Vec<(&'static str, &'static str, &'static str)>> = std::sync::LazyLock::new(|| {
    include_str!("speaker_names_ar.tsv")
        .lines()
        .filter_map(|l| l.split_once('\t').map(|(en, _)| en.trim()))
        .filter(|en| !en.contains(' '))
        .filter_map(|en| {
            let at = en.find(['\'', '-'])?;
            let (a, b) = (&en[..at], &en[at + 1..]);
            let capital = |w: &str| w.chars().count() >= 2 && w.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && w.chars().all(|c| c.is_ascii_alphabetic());
            (capital(a) && capital(b)).then_some((en, a, b))
        })
        .collect()
});

/// A two-part name as the game writes it, however the OCR read it: "Dre Quan" or "DreQuan" -> "Dre'Quan".
fn canonical(name: &str) -> String {
    let squash = |s: &str| s.chars().filter(|c| c.is_alphabetic()).collect::<String>().to_lowercase();
    let sq = squash(name);
    MARKED.iter().find(|(en, _, _)| squash(en) == sq).map_or_else(|| name.to_string(), |(en, _, _)| en.to_string())
}

/// A two-part name at the start of a line whose colon the OCR lost with its apostrophe or hyphen
/// ("Dre Quan A'ight, we gonna…", "DreQuan Yo", "Bae Luxe Hey"): the name, its colour (or the plain one),
/// the rest. Its first part alone too ("Dre so we gonna lock that one in"), when that part is coloured as
/// a name. These lines went whole to the translator, the name in brackets or quotes ("(دري كوان)") or gone.
fn split_lost_marks<'a>(en: &'a str, phrases: &[(String, String)]) -> Option<(String, String, &'a str)> {
    // the words with where they start
    let mut words: Vec<(usize, &str)> = Vec::new();
    let mut from = 0;
    for w in en.split_whitespace().take(3) {
        let at = en[from..].find(w)? + from;
        words.push((at, w));
        from = at + w.len();
    }
    let bare = |w: &str| w.trim_end_matches(|c: char| matches!(c, ':' | '.' | '…' | ',' | ';')).to_lowercase();
    let first = bare(words.first()?.1);
    let second = words.get(1).map(|(_, w)| bare(w));
    for (name, a, b) in MARKED.iter() {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        // the name's colour: a highlighted phrase that is the name or one of its parts
        let color = phrases
            .iter()
            .find(|(p, _)| {
                let p = bare(&crate::ocr::joined_name(p.trim()));
                p == a || p == b || p == name.to_lowercase() || p == format!("{a} {b}") || p == format!("{a}{b}")
            })
            .map(|(_, c)| c.clone());
        let used = if first == a && second.as_deref() == Some(b.as_str()) {
            2
        } else if first == format!("{a}{b}") {
            1
        } else if first == a && a.chars().count() >= 3 && phrases.iter().any(|(p, _)| bare(p.trim()) == a) {
            1
        } else {
            continue;
        };
        let end = words.get(used - 1).map(|(at, w)| at + w.len())?;
        let rest = en[end..].trim_start_matches(|c: char| matches!(c, '.' | ':' | '…' | ',' | ';')).trim_start();
        if rest.chars().filter(|c| c.is_alphabetic()).count() < 2 {
            return None;
        }
        return Some((name.to_string(), color.unwrap_or_else(|| PLAIN_NAME_COLOR.to_string()), rest));
    }
    None
}

/// "Lucia.:" / "Jason…:" -> "Lucia" / "Jason": the name without its colon or the dots the OCR reads
/// next to it.
fn bare_name(tagged: &str) -> String {
    let name = crate::ocr::joined_name(tagged);
    name.trim_end_matches(':').trim_end_matches(|c: char| matches!(c, '.' | '…' | ',' | ';')).trim().to_string()
}

/// A name as the lists hold it: lower case, plain apostrophes and hyphens.
fn key(name: &str) -> String {
    crate::ocr::plain_marks(name).to_lowercase()
}

/// One of the game's main people (KNOWN) in Arabic, also as the OCR misreads the longer names: without
/// the apostrophe or hyphen ("DreQuan", "Dre Quan"), or a letter off ("Dre'Quen", "Dre'Ouan").
fn known_ar(low: &str) -> Option<&'static str> {
    if let Some((_, ar)) = KNOWN.iter().find(|(en, _)| *en == low) {
        return Some(ar);
    }
    let squash = |s: &str| s.chars().filter(|c| c.is_alphabetic()).collect::<String>();
    let sq = squash(low);
    if sq.chars().count() < 7 {
        return None;
    }
    KNOWN
        .iter()
        .map(|(en, ar)| (closeness(&squash(en), &sq), ar))
        .filter(|(c, _)| *c >= 0.85)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, ar)| *ar)
}

/// A "Name:" in front that the colour check missed (a pale name, or one over a bright sky): (name,
/// the rest). The caller takes it only for a name it knows (the game's people, a reviewed name, or a
/// sentence it knows without it), so a white "Tip:" stays part of the text. Never a language tag.
pub fn plain_name(en: &str) -> Option<(String, &str)> {
    if any_language_tag(en).is_some() {
        return None;
    }
    let (tagged, rest) = crate::ocr::split_name(en)?;
    if rest.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return None;
    }
    Some((canonical(&bare_name(&tagged)), rest))
}

/// One of the game's people (as KNOWN lists them, or the list of the game's speakers).
pub fn is_known(name: &str) -> bool {
    let low = key(name);
    known_ar(&low).is_some() || listed_ar(&low).is_some() || NAMES_FA.contains_key(&low)
}

/// The game's speakers as an Arabic subtitle names them, reviewed: speaker_names_ar.tsv (English,
/// a tab, the Arabic; the names in the game's text, with the roles translated: "The Man" is
/// "الرجل"). Ahead of the downloaded translations, whose line of the same text is often a line of
/// dialogue ("Mother..."), not the name.
static NAMES_AR: std::sync::LazyLock<std::collections::HashMap<String, &'static str>> = std::sync::LazyLock::new(|| {
    include_str!("speaker_names_ar.tsv")
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(en, ar)| (en.trim().to_lowercase(), ar.trim()))
        .filter(|(en, ar)| !en.is_empty() && !ar.is_empty())
        .collect()
});

/// Gamefa (owner 2026-12-17, F175/F176: "Conductor" as «سرمهندس», "Local" as «محلیه», the translator's word for the name
/// alone): the same in Persian, speaker_names_fa.tsv, with a few roles the Arabic list has elsewhere.
static NAMES_FA: std::sync::LazyLock<std::collections::HashMap<String, &'static str>> = std::sync::LazyLock::new(|| {
    include_str!("speaker_names_fa.tsv")
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(en, fa)| (key(en.trim()), fa.trim()))
        .filter(|(en, fa)| !en.is_empty() && !fa.is_empty())
        .collect()
});

/// A speaker of the game as Persian subtitles name them, "Guard 2" with its number; None: not in the list.
pub fn listed_fa(name: &str) -> Option<String> {
    let low = key(name.trim());
    if let Some(fa) = NAMES_FA.get(&low) {
        return Some(fa.to_string());
    }
    let (role, n) = low.rsplit_once(' ').filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))?;
    Some(format!("{} {n}", NAMES_FA.get(role)?))
}

/// A speaker of the game in Arabic, from the list (`low`: the name in lower case).
fn listed_ar(low: &str) -> Option<&'static str> {
    NAMES_AR.get(low).copied()
}

/// The colour a name the colour check missed is drawn in: the subtitles' own near-white.
pub const PLAIN_NAME_COLOR: &str = "#f2f2f2";

/// Gamefa PC 0.1.13 (owner 2026-11-23: "the names on the PC in the same colour as the names in the game"): the
/// colours of the Gamefa phone app (0.4.49, SubStyle.kt), so a character has the same colour on both: the main four
/// as in the game (a letter off from the OCR still theirs), anyone else the colour the game drew the name in, or
/// one of eight picked by the name (Java's String.hashCode, as the phone) when it was drawn white.
const GAMEFA_MAIN: [(&str, &str); 4] = [("JASON", "#ffd25a"), ("LUCIA", "#ff5c5c"), ("BRIAN", "#ff7eb6"), ("CAL", "#7ce38b")];
const GAMEFA_OTHER: [&str; 8] = ["#ffa94d", "#6fc3ff", "#c792ea", "#4dd0e1", "#d4e157", "#ffb38a", "#b39ddb", "#4db6ac"];

/// a and b differ by one letter at most (one changed, added or left out)
fn near1(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (mut i, mut j, mut d) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        d += 1;
        if d > 1 {
            return false;
        }
        if a.len() > b.len() {
            i += 1;
        } else if a.len() < b.len() {
            j += 1;
        } else {
            i += 1;
            j += 1;
        }
    }
    d + (a.len() - i) + (b.len() - j) <= 1
}

/// The colour a speaker's name is drawn in (`name`: as the game wrote it; `seen`: the colour read off the picture).
pub fn gamefa_color(name: &str, seen: &str) -> String {
    let n = name.trim().to_uppercase();
    if let Some((_, c)) = GAMEFA_MAIN.iter().find(|(m, _)| *m == n) {
        return c.to_string();
    }
    if n.chars().count() >= 4 {
        if let Some((_, c)) = GAMEFA_MAIN.iter().find(|(m, _)| (m.len() as i64 - n.chars().count() as i64).abs() <= 1 && near1(m, &n)) {
            return c.to_string();
        }
    }
    if !seen.is_empty() && !seen.eq_ignore_ascii_case(PLAIN_NAME_COLOR) {
        return seen.to_string();
    }
    let h = n.encode_utf16().fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(u as i32));
    GAMEFA_OTHER[h.rem_euclid(GAMEFA_OTHER.len() as i32) as usize].to_string()
}

/// The line without a "Name:" in front (colour not known yet: for the memory check only).
pub fn without_name(en: &str) -> Option<&str> {
    // (a garbled tag first: "Elli Italian:" also reads as a name)
    if let Some((_, s)) = any_language_tag(en) {
        return Some(s);
    }
    let rest = crate::ocr::split_name(en)
        .map(|(_, rest)| rest)
        .or_else(|| split_lost_marks(en, &[]).map(|(_, _, rest)| rest))
        // (a garbled name of one of the game's people: "|ason:", "lucia:", "Lucia :")
        .or_else(|| loose_known(en).map(|(_, rest)| rest))
        .unwrap_or(en);
    let rest = any_language_tag(rest).map(|(_, s)| s).unwrap_or(rest);
    (rest.len() < en.len()).then_some(rest)
}

/// The sentence alone, for the memory check and the log: no cues, no name, no "In Spanish:".
pub fn sentence_of(en: &str) -> String {
    let clean = take_cues(en).map(|(_, t)| t).unwrap_or_else(|| en.to_string());
    without_name(&clean).unwrap_or(&clean).to_string()
}

/// The highlighted phrases of the sentence without the name (the name is not a highlighted word in it).
pub fn phrases_without(phrases: &[(String, String)], name: &str) -> Vec<(String, String)> {
    let tag = format!("{name}:");
    phrases
        .iter()
        .filter_map(|(p, c)| {
            // (the name's apostrophe may be read another way in the phrase: "Dre’Quan:")
            let plain = crate::ocr::joined_name(p);
            let rest = match plain.strip_prefix(&tag) {
                Some(r) => r.trim().to_string(),
                None => p.clone(),
            };
            (!rest.is_empty()).then(|| (rest, c.clone()))
        })
        .collect()
}

/// Languages written in the Arabic script: the name is written in it. Others keep the game's name.
fn arabic_script(lang: &str) -> bool {
    matches!(lang, "ar" | "fa" | "ur")
}

/// The game's people, as their names are usually written in Arabic.
const KNOWN: &[(&str, &str)] = &[
    ("lucia", "لوسيا"),
    ("jason", "جيسون"),
    ("cal", "كال"),
    ("boobie", "بوبي"),
    ("dre'quan", "دريكوان"),
    ("drequan", "دريكوان"),
    ("brian", "براين"),
    ("raul", "راؤول"),
    ("bae-luxe", "بي-لوكس"),
    ("roxy", "روكسي"),
    ("real dimez", "ريال دايمز"),
    ("mike", "مايك"),
    ("michael", "مايكل"),
    ("trevor", "تريفور"),
    ("franklin", "فرانكلين"),
    ("lamar", "لامار"),
];

/// Roles the game puts where a name goes ("Cop:", "Prison Guard:"): translated, never spelt out in
/// Arabic letters ("كوب"). Arabic, with the article, as the subtitle names a person.
const ROLES: &[(&str, &str)] = &[
    ("cop", "الشرطي"),
    ("cops", "الشرطة"),
    ("police", "الشرطة"),
    ("police officer", "ضابط الشرطة"),
    ("officer", "الضابط"),
    ("deputy", "نائب الشريف"),
    ("sheriff", "الشريف"),
    ("trooper", "شرطي الولاية"),
    ("detective", "المحقق"),
    ("sergeant", "الرقيب"),
    ("captain", "النقيب"),
    ("agent", "العميل"),
    ("soldier", "الجندي"),
    ("guard", "الحارس"),
    ("prison guard", "حارس السجن"),
    ("security guard", "حارس الأمن"),
    ("security", "الأمن"),
    ("bouncer", "حارس الملهى"),
    ("dispatch", "مركز البلاغات"),
    ("dispatcher", "مركز البلاغات"),
    ("operator", "عامل الهاتف"),
    ("pilot", "الطيار"),
    ("driver", "السائق"),
    ("cashier", "أمين الصندوق"),
    ("clerk", "الموظف"),
    ("teller", "الصرّاف"),
    ("bank teller", "صرّاف البنك"),
    ("bartender", "النادل"),
    ("waiter", "النادل"),
    ("waitress", "النادلة"),
    ("customer", "الزبون"),
    ("shopkeeper", "صاحب المتجر"),
    ("owner", "المالك"),
    ("manager", "المدير"),
    ("boss", "الزعيم"),
    ("worker", "العامل"),
    ("mechanic", "الميكانيكي"),
    ("attendant", "العامل"),
    ("salesman", "البائع"),
    ("dealer", "التاجر"),
    ("doctor", "الطبيب"),
    ("nurse", "الممرضة"),
    ("paramedic", "المسعف"),
    ("reporter", "المراسل"),
    ("news anchor", "مذيع الأخبار"),
    ("anchor", "المذيع"),
    ("announcer", "المذيع"),
    ("host", "المقدّم"),
    ("radio host", "مذيع الراديو"),
    ("dj", "منسّق الأغاني"),
    ("caller", "المتصل"),
    ("voice", "الصوت"),
    ("man", "الرجل"),
    ("woman", "المرأة"),
    ("guy", "الرجل"),
    ("girl", "الفتاة"),
    ("boy", "الفتى"),
    ("kid", "الطفل"),
    ("old man", "العجوز"),
    ("old woman", "العجوز"),
    ("homeless man", "المشرّد"),
    ("pedestrian", "أحد المارة"),
    ("passerby", "أحد المارة"),
    ("local", "أحد السكان"),
    ("neighbor", "الجار"),
    ("neighbour", "الجار"),
    ("tourist", "السائح"),
    ("stranger", "الغريب"),
    ("hostage", "الرهينة"),
    ("inmate", "السجين"),
    ("prisoner", "السجين"),
    ("thug", "البلطجي"),
    ("goon", "البلطجي"),
    ("gangster", "رجل العصابة"),
    ("gang member", "عضو العصابة"),
    ("biker", "سائق الدراجة"),
    ("crowd", "الحشد"),
    ("everyone", "الجميع"),
    ("all", "الجميع"),
];

/// A role in place of a name ("Cop", "Prison Guard"), or a title before one ("Officer Smith").
pub fn is_role(name: &str) -> bool {
    let low = name.to_lowercase();
    let first = low.split_whitespace().next().unwrap_or("");
    ROLES.iter().any(|(en, _)| *en == low || *en == first)
}

/// A role (or a title and a name) in Arabic: "Cop" -> "الشرطي", "Officer Smith" -> "الضابط سميث".
fn role_ar(name: &str) -> Option<String> {
    let low = name.to_lowercase();
    // "The Man": the role ("ذ مان" was "The" and "Man" spelt out)
    let low = low.strip_prefix("the ").unwrap_or(&low).to_string();
    if let Some((_, ar)) = ROLES.iter().find(|(en, _)| *en == low) {
        return Some(ar.to_string());
    }
    // "Guard 2": the role, then its number
    if let Some((role, n)) = low.rsplit_once(' ').filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        if let Some(ar) = role_ar(role) {
            return Some(format!("{ar} {n}"));
        }
    }
    let (first, rest) = low.split_once(' ')?;
    let (_, title) = ROLES.iter().find(|(en, _)| *en == first)?;
    let person = KNOWN.iter().find(|(en, _)| *en == rest).map(|(_, ar)| ar.to_string()).unwrap_or_else(|| rest.split('-').map(transliterate).collect::<Vec<_>>().join("-"));
    Some(format!("{title} {person}"))
}

/// The name as the target language writes it. `reviewed`: a reviewed translation of the name alone
/// (the downloaded translations can carry the names the game's people go by).
/// Gamefa PC 0.1.14: the names as the Gamefa phone app writes them (SubStyle.kt's NAMES_FA)
const GAMEFA_NAMES_FA: [(&str, &str); 5] = [("jason", "جیسون"), ("lucia", "لوسیا"), ("cal", "کال"), ("mandy", "مندی"), ("brian", "برایان")];

/// The name as it is written in `lang`. Gamefa PC 0.1.14 (no VI Translator pack any more, whose lines named the
/// people in Persian): in Persian the phone app's names first, and anything else in Persian letters (ی, ک).
pub fn name_in(lang: &str, name: &str, reviewed: Option<String>) -> String {
    if lang == "fa" {
        let low = name.trim().to_lowercase();
        if let Some((_, fa)) = GAMEFA_NAMES_FA.iter().find(|(en, _)| *en == low) {
            return fa.to_string();
        }
        if let Some(fa) = listed_fa(name) {
            return fa;
        }
        return fa_letters(&name_in_core(lang, name, reviewed));
    }
    name_in_core(lang, name, reviewed)
}

fn fa_letters(s: &str) -> String {
    s.replace(['ي', 'ى'], "ی").replace('ك', "ک")
}

/// The names of the other games (config::MORE_GAMES) as Iranian players write them; the server's prompt has the same.
const MORE_GAMES_NAMES_FA: [(&str, &str); 327] = [
    ("grace", "گریس"), ("ashcroft", "اشکرافت"), ("leon", "لئون"), ("kennedy", "کندی"), ("victor", "ویکتور"), ("gideon", "گیدئون"),
    ("alyssa", "آلیسا"), ("nathan", "نیتن"), ("dempsey", "دمپسی"), ("kratos", "کریتوس"), ("atreus", "آترئوس"), ("loki", "لوکی"),
    ("freya", "فریا"), ("freyr", "فریر"), ("mimir", "میمیر"), ("brok", "براک"), ("sindri", "سیندری"), ("odin", "اودین"),
    ("thor", "ثور"), ("thrud", "ثرود"), ("sif", "سیف"), ("heimdall", "هایمدال"), ("tyr", "تیر"), ("angrboda", "آنگربودا"),
    ("faye", "فی"), ("arthur", "آرتور"), ("morgan", "مورگان"), ("dutch", "داچ"), ("john", "جان"), ("marston", "مارستون"),
    ("hosea", "هوزیا"), ("sadie", "سیدی"), ("micah", "مایکا"), ("charles", "چارلز"), ("javier", "خاویر"), ("bill", "بیل"),
    ("lenny", "لنی"), ("abigail", "ابیگیل"), ("jack", "جک"), ("uncle", "عمو"), ("strauss", "اشتراوس"), ("pearson", "پیرسون"),
    ("sean", "شان"), ("karen", "کارن"),
    // (2026-12-23: Cyberpunk 2077, Death Stranding 2; The Witcher 3 and Elden Ring write no names)
    ("v", "وی"), ("johnny", "جانی"), ("silverhand", "سیلورهند"), ("jackie", "جکی"), ("welles", "ولز"), ("judy", "جودی"), ("alvarez", "آلوارز"),
    ("panam", "پانام"), ("palmer", "پالمر"), ("goro", "گورو"), ("takemura", "تاکمورا"), ("evelyn", "اولین"), ("parker", "پارکر"), ("dexter", "دکستر"),
    ("dex", "دکس"), ("deshawn", "دشاون"), ("t-bug", "تی‌باگ"), ("viktor", "ویکتور"), ("vik", "ویک"), ("vektor", "وکتور"), ("misty", "میستی"),
    ("rogue", "روگ"), ("kerry", "کری"), ("eurodyne", "یورودین"), ("river", "ریور"), ("ward", "وارد"), ("claire", "کلر"), ("saul", "ساول"),
    ("mitch", "میچ"), ("hanako", "هاناکو"), ("yorinobu", "یورینوبو"), ("saburo", "سابورو"), ("arasaka", "آراساکا"), ("adam", "آدام"),
    ("smasher", "اسمشر"), ("alt", "آلت"), ("cunningham", "کانینگهام"), ("delamain", "دلامین"), ("placide", "پلاسید"), ("brigitte", "بریژیت"),
    ("meredith", "مردیت"), ("stout", "استاوت"), ("royce", "رویس"), ("oda", "اودا"), ("padre", "پادره"), ("wakako", "واکاکو"), ("okada", "اوکادا"),
    ("regina", "رجینا"), ("jones", "جونز"), ("songbird", "سانگ‌برد"), ("reed", "رید"), ("solomon", "سالومون"), ("myers", "مایرز"),
    ("rosalind", "روزالیند"), ("alex", "الکس"), ("hansen", "هنسن"), ("kurt", "کرت"), ("skippy", "اسکیپی"), ("dum", "دام"), ("el", "ال"),
    ("gallo", "گایو"), ("mama", "ماما"), ("sam", "سم"), ("porter", "پورتر"), ("bridges", "بریجز"), ("fragile", "فرجایل"), ("tarman", "تارمن"),
    ("dollman", "دالمن"), ("rainy", "رینی"), ("tomorrow", "تومارو"), ("higgs", "هیگز"), ("monaghan", "موناهان"), ("deadman", "ددمن"),
    ("heartman", "هارتمن"), ("die-hardman", "دای‌هاردمن"), ("neil", "نیل"), ("vana", "وانا"), ("lucy", "لوسی"), ("lou", "لو"), ("charlie", "چارلی"),
    ("ratatoskr", "راتاتوسکر"), ("deputy", "معاون کلانتر"), ("sheriff", "کلانتر"), ("shopkeeper", "مغازه‌دار"), ("stranger", "غریبه"),
    // (Phantom Blade Zero)
    ("soul", "سول"), ("zuo", "زو"), ("shang", "شانگ"), ("mu", "مو"), ("tianmiao", "تیان‌میائو"), ("xiaokui", "شیائوکوی"), ("inanis", "اینانیس"), ("chord", "کورد"), ("meng", "منگ"),
    ("hua", "هوا"), ("leng", "لنگ"), ("tu", "تو"), ("huangxing", "هوانگ‌شینگ"), ("mó", "مو"), ("yuan", "یوان"), ("lei", "لی"), ("dang", "دانگ"),
    // (Call of Duty: Modern Warfare 4, Battlefield 6)
    ("park", "پارک"), ("cho", "چو"), ("chow", "چاو"), ("dunn", "دان"), ("jae", "جه"), ("jae-woo", "جه‌وو"), ("yun", "یون"), ("west", "وست"), ("lt.", "ستوان"),
    ("sgt.", "گروهبان"), ("cpl.", "سرجوخه"), ("pvt.", "سرباز"), ("pfc.", "سرباز"), ("capt.", "سروان"), ("maj.", "سرگرد"), ("col.", "سرهنگ"), ("gen.", "ژنرال"), ("captain", "کاپیتان"),
    ("sergeant", "گروهبان"), ("price", "پرایس"), ("laswell", "لاسول"), ("graves", "گریوز"), ("valeria", "والریا"), ("milena", "میلنا"), ("archer", "آرچر"), ("makarov", "ماکاروف"), ("ghost", "گوست"),
    ("soap", "سوپ"), ("gaz", "گز"), ("kyle", "کایل"), ("garrick", "گریک"), ("farah", "فرح"), ("alejandro", "الخاندرو"), ("nikolai", "نیکولای"), ("shepherd", "شپرد"), ("ri", "ری"),
    ("seung-ho", "سونگ‌هو"), ("ju-young", "جو‌یونگ"), ("ko", "کو"), ("kwon", "کوون"), ("moon", "مون"), ("shaw", "شاو"), ("blix", "بلیکس"), ("watcher", "واچر"), ("murphy", "مورفی"),
    ("mills", "میلز"), ("carter", "کارتر"), ("haz", "هز"), ("gecko", "گکو"), ("espina", "اسپینا"), ("lopez", "لوپز"), ("kincaid", "کینکید"), ("hemlock", "هملاک"), ("selim", "سلیم"),
    ("fayek", "فایق"), ("al-khatib", "الخطیب"), ("blake", "بلیک"), ("pax", "پکس"), ("armata", "آرماتا"), ("spokesperson", "سخنگو"), ("fernandez", "فرناندز"), ("alpha-one", "آلفا یک"), ("tempest", "تمپست"),
    ("vortex", "ورتکس"), ("dagger", "دگر"), ("news", "خبر"), ("reporter", "خبرنگار"), ("marine", "تفنگدار"), ("soldier", "سرباز"), ("pilot", "خلبان"), ("operator", "اپراتور"), ("radio", "بی‌سیم"),
    ("commander", "فرمانده"),
    // (Kingdom Come: Deliverance II)
    ("henry", "هنری"), ("hans", "هانس"), ("capon", "کاپون"), ("zizka", "ژیژکا"), ("žižka", "ژیژکا"), ("katherine", "کاترین"), ("godwin", "گادوین"), ("istvan", "ایشتوان"),
    ("toth", "توت"), ("erik", "اریک"), ("markvart", "مارکوارت"), ("aulitz", "آولیتس"), ("sigismund", "زیگیسموند"), ("hanush", "هانوش"), ("radzig", "رادزیگ"),
    ("bergow", "برگوف"), ("otto", "اوتو"), ("samuel", "ساموئل"), ("musa", "موسی"), ("janosh", "یانوش"), ("kubyenka", "کوبینکا"), ("adder", "ادر"), ("rosa", "روزا"),
    ("ruthard", "روتارد"), ("klara", "کلارا"), ("theresa", "ترزا"), ("radovan", "رادووان"), ("kreyzl", "کریزل"), ("ulrich", "اولریش"), ("ulrika", "اولریکا"), ("betty", "بتی"),
    ("johanka", "یوهانکا"), ("mikesh", "میکش"), ("semine", "سمین"), ("menhard", "منهارد"), ("jobst", "یوبست"), ("gnarly", "نارلی"), ("mutt", "مات"),
    ("innkeeper", "مهمان‌خانه‌دار"), ("blacksmith", "آهنگر"), ("chamberlain", "پیشکار"), ("widow", "بیوه"), ("miller", "آسیابان"), ("bailiff", "مباشر"), ("father", "پدر"),
    ("master", "استاد"), ("merchant", "بازرگان"), ("lord", "لرد"), ("lady", "بانو"), ("sir", "سر"), ("king", "شاه"), ("bandit", "راهزن"), ("beggar", "گدا"), ("villager", "روستایی"),
    ("herbalist", "عطار"), ("guard", "نگهبان"), ("sexton", "خادم کلیسا"), ("scribe", "کاتب"), ("townsman", "شهری"), ("peasant", "دهقان"),
    // (Crimson Desert)
    ("kliff", "کلیف"), ("oongka", "اونگکا"), ("yann", "یان"), ("naira", "نایرا"), ("damiane", "دامیان"), ("myurdin", "میوردین"), ("duane", "دوئین"), ("alustin", "آلوستین"),
    ("caliburn", "کالیبرن"), ("gabriel", "گابریل"), ("barden", "باردن"), ("middler", "میدلر"), ("williem", "ویلیام"), ("lanford", "لنفورد"),
    ("stefan", "استفان"), ("serkis", "سرکیس"), ("alan", "آلن"), ("marius", "ماریوس"), ("octavius", "اکتاویوس"), ("shakatu", "شاکاتو"), ("torstein", "تورستاین"),
    ("goyen", "گوین"), ("jian", "جیان"), ("woosa", "ووسا"), ("tristan", "تریستان"), ("beloth", "بلوث"), ("ludvig", "لودویگ"), ("marek", "مارک"), ("ross", "راس"),
    ("greymane", "گری‌مین"), ("greymanes", "گری‌مین‌ها"), ("freesword", "شمشیرزن"), ("ambassador", "سفیر"), ("marquis", "مارکی"), ("grimnir", "گریمنیر"),
    ("matthias", "ماتیاس"), ("andrew", "اندرو"),
    // (whole names, whose words go the other way round in Persian)
    ("white crow", "کلاغ سفید"), ("wandering freesword", "شمشیرزن سرگردان"), ("corrupted caliburn", "کالیبرن تباه‌شده"), ("noble punter", "قمارباز اشراف‌زاده"),
    ("reed devil", "شیطان نیزار"), ("moon reaper", "دروگر ماه"), ("delegation ambassador", "سفیر هیئت"), ("hernandian guard", "نگهبان هرناندی"), ("dry devil", "شیطان خشک"),
    ("forgotten general", "ژنرال فراموش‌شده"), ("hired hand", "کارگر روزمزد"),
];

/// F212 (2026-12-23, seen on screenshots): Red Dead Redemption 2 writes the speaker's name in grey with no colon ("Hosea When I
/// die, I just want to be buried with friends.", "Deputy You can't have it."), and the reader loses the colon after Cyberpunk's
/// dark red names ("Dexter Would you rather…"): every line went to the translator with the name as its first word and was
/// dubbed in the one voice of the lines without a name. The names each game's lines start with.
const BARE_NAMES: [(&str, &str); 6] = [
    ("rdr2", "arthur|arthur morgan|dutch|john|hosea|micah|charles|javier|bill|lenny|sean|kieran|sadie|mrs. adler|abigail|mary|miss grimshaw|grimshaw|susan|karen|tilly|mary-beth|molly|jack|strauss|herr strauss|pearson|swanson|reverend swanson|trelawny|bronte|angelo bronte|milton|agent milton|colm|cornwall|eagle flies|rains fall"),
    ("cyberpunk", "v|johnny|jackie|judy|panam|takemura|goro|evelyn|dexter|dex|t-bug|viktor|vik|misty|rogue|kerry|river|claire|saul|mitch|hanako|yorinobu|saburo|smasher|adam smasher|alt|delamain|placide|brigitte|meredith|royce|oda|padre|wakako|regina|songbird|reed|myers|alex|hansen|skippy|dum dum|el gallo|mama welles"),
    ("gowr", "kratos|atreus|mimir|freya|freyr|brok|sindri|odin|thor|thrud|sif|heimdall|tyr|angrboda|ratatoskr|the squirrel|durlin|hildisvini|lunda|surtr|faye"),
    ("re9", "leon|grace|victor|gideon|zeno|emily|alyssa|sherry|nathan|dempsey|chris"),
    ("ds2", "sam|tarman|dollman|higgs|deadman|heartman|die-hardman|neil|lucy|charlie"),
    // (U6: only where the name's colour does not tell, see ocr::tinted_names: a stream whose colours are washed out)
    ("crimson", "kliff|oongka|yann|naira|damiane|myurdin|duane|alustin|gabriel caliburn|corrupted caliburn|caliburn|barden middler|williem middler|stefan lanford|alan serkis|marius|octavius|shakatu|torstein|goyen|jian|woosa|tristan|ludvig|marek|ross|carl|white crow|greymane|reed devil|delegation ambassador|wandering freesword|hernandian guard"),
];
/// People without a name of their own: only before a word a sentence starts with ("Sheriff Gray" is a man's name).
const BARE_ROLES: &str = "uncle|deputy|sheriff|shopkeeper|stranger|man|woman|boy|girl|lawman|guard|gunsmith|doctor|bartender|butcher|barber|clerk|driver|conductor|farmer|soldier|preacher|prisoner|officer";
/// (family names and the like: "Hosea Matthews is…" is no line of Hosea's)
const BARE_AFTER: &str = "morgan|marston|matthews|bell|smith|chatenay|escuella|williamson|summers|macguire|duffy|adler|roberts|linton|gillis|jones|jackson|gaskill|o'shea|van|o'driscoll|silverhand|welles|alvarez|palmer|takemura|parker|deshawn|vektor|olszewski|eurodyne|ward|russell|bright|anderson|arasaka|smasher|cunningham|stout|okada|ibarra|reed|xander|odinson|kennedy|ashcroft|gideon|birkin|dempsey|redfield|porter|bridges|monaghan|vana";
const BARE_STARTS: &str = "i|i'm|i'll|i've|i'd|you|you're|you've|you'll|you'd|we|we're|we've|we'll|he|he's|she|she's|they|they're|it|it's|the|this|that|that's|there|there's|these|those|what|what's|who|who's|where|when|why|how|which|come|go|get|give|let|let's|look|listen|don't|do|did|does|didn't|no|not|yes|yeah|okay|oh|ah|hey|hello|hi|well|now|so|but|and|if|my|your|our|his|her|their|a|an|any|some|can|can't|could|would|will|won't|should|must|just|please|thank|thanks|sorry|sure|good|stop|wait|here|all|are|aren't|is|isn't|was|were|have|haven't|has|had|maybe|never|nothing|nobody|one|as|at|for|from|in|on|with";

/// How many words at the start of a line of `game` are its speaker's name written without a colon (0: none are).
pub fn bare_name_len(game: &str, tokens: &[&str]) -> usize {
    let Some((_, names)) = BARE_NAMES.iter().find(|(g, _)| *g == game) else { return 0 };
    let has = |list: &str, w: &str| list.split('|').any(|x| x == w);
    let low = |t: &str| crate::ocr::plain_marks(t).to_lowercase();
    for n in (1..=3usize).rev() {
        if tokens.len() <= n || !tokens[..n].iter().all(|t| t.chars().next().is_some_and(|c| c.is_ascii_uppercase())) {
            continue;
        }
        let name = low(&tokens[..n].join(" "));
        let role = has(BARE_ROLES, &name);
        if !role && !has(names, &name) {
            continue;
        }
        // (the line itself: a capital, a number or a mark that opens one)
        let next = low(tokens[n].trim_start_matches(|c: char| !c.is_alphanumeric()));
        let next = next.trim_end_matches(|c: char| !c.is_alphanumeric());
        let next = next.strip_suffix("'s").filter(|w| !has(BARE_STARTS, &format!("{w}'s"))).unwrap_or(next);
        let opens = tokens[n].chars().find(|c| c.is_alphanumeric()).is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        let ok = opens && if role { has(BARE_STARTS, next) } else { !has(BARE_AFTER, next) && !has(names, next) };
        return if ok { n } else { 0 };
    }
    0
}

/// Phantom Blade Zero writes who speaks alone on the line over theirs ("Lei Dang"): a few words with their capitals and no mark at the
/// end. (A sentence that goes on under its first line fills that line: never this short.)
fn name_alone(tokens: &[&str]) -> bool {
    let small = |t: &str| matches!(t, "of" | "the" | "and" | "in");
    (1..=4).contains(&tokens.len())
        && tokens[0].chars().next().is_some_and(char::is_uppercase)
        && tokens.iter().all(|t| small(t) || t.chars().next().is_some_and(char::is_uppercase))
        && tokens.iter().all(|t| t.chars().all(|c| c.is_alphabetic() || matches!(c, '-' | '\'' | '’')))
        && tokens.iter().map(|t| t.chars().count()).sum::<usize>() >= 2
}

/// The colon a game does not write after its speaker's name, or the reader lost, put on it: the line is then read as every
/// "Name: line" is. True: one was put.
pub fn colon_after_name(game: &str, words: &mut [crate::ocr::Word]) -> bool {
    let line: Vec<crate::ocr::Word> = crate::ocr::top_line(words).into_iter().cloned().collect();
    let tokens: Vec<&str> = line.iter().map(|w| w.text.as_str()).collect();
    if crate::ocr::name_len(&tokens).is_some() {
        return false;
    }
    let n = if game == "pbz" && words.len() > line.len() && name_alone(&tokens) { tokens.len() } else { bare_name_len(game, &tokens) };
    let Some(last) = n.checked_sub(1).and_then(|i| line.get(i)) else { return false };
    match words.iter_mut().find(|w| w.rect == last.rect && w.text == last.text) {
        Some(w) => {
            w.text.push(':');
            true
        }
        None => false,
    }
}

/// A label with a colon that is no one speaking ("Tip:", "Objective:"), as the server's NOT_SPEAKERS.
pub fn is_label(name: &str) -> bool {
    let low = key(name.split_whitespace().next().unwrap_or(""));
    "tip|hint|note|objective|mission|goal|warning|tutorial|new|task|time|reward|bonus|challenge|location|press|hold|tap|status|distance|cash|wanted".split('|').any(|w| w == low)
}

/// A word of a name in Persian letters: the known ones as they are written, any other by its sound.
fn word_fa(word: &str) -> String {
    let known = GAMEFA_NAMES_FA.iter().chain(MORE_GAMES_NAMES_FA.iter()).chain(crate::gamefa_games::SCRIPT_NAMES_FA.iter()).find(|(en, _)| *en == word).map(|(_, fa)| fa.to_string());
    known.or_else(|| KNOWN.iter().find(|(en, _)| *en == word).map(|(_, ar)| fa_letters(ar))).unwrap_or_else(|| word.split('-').map(transliterate_fa).collect::<Vec<_>>().join("-"))
}

fn name_in_core(lang: &str, name: &str, reviewed: Option<String>) -> String {
    if !arabic_script(lang) {
        return crate::ocr::plain_marks(name);
    }
    // (no English letter in it: written already. A page read again kept its line, its name with it, and
    // "بي-لوكس" was spelled again letter by letter: the Arabic ones dropped, "-" left)
    if !name.chars().any(|c| c.is_ascii_alphabetic()) {
        return name.to_string();
    }
    let low = key(name);
    if let Some(ar) = known_ar(&low) {
        return ar.to_string();
    }
    if lang == "ar" {
        if let Some(ar) = listed_ar(&low) {
            return ar.to_string();
        }
        if let Some(r) = role_ar(name) {
            return r;
        }
    }
    // a reviewed translation of the name alone: the downloaded line "Lucia." comes with its full stop
    // ("لوسيا."), and only a name-sized one is a name (not a sentence that happens to match)
    let words = name.split_whitespace().count();
    let reviewed = reviewed.map(|r| r.trim().trim_end_matches(|c: char| matches!(c, ':' | '.' | '…' | '!' | '?' | '،' | '؟' | ',' | '؛')).trim().to_string());
    if let Some(r) = reviewed.filter(|r| !r.is_empty() && r.split_whitespace().count() <= words + 1 && !r.contains(|c: char| matches!(c, '.' | '!' | '?' | '؟' | '،'))) {
        return r;
    }
    if lang == "fa" {
        if let Some((_, fa)) = MORE_GAMES_NAMES_FA.iter().chain(crate::gamefa_games::SCRIPT_NAMES_FA.iter()).find(|(en, _)| en.contains(' ') && *en == low) {
            return fa.to_string();
        }
        return low.split(' ').filter(|w| !w.is_empty() && *w != "the").map(word_fa).collect::<Vec<_>>().join(" ");
    }
    // each word on its own ("Officer Smith"); a word that is one of the known names is written as they are,
    // and an English "the" is left out (never "ذ")
    low.split(' ')
        .filter(|word| !word.is_empty() && *word != "the")
        .map(|word| {
            KNOWN
                .iter()
                .find(|(en, _)| *en == word)
                .map(|(_, ar)| ar.to_string())
                .unwrap_or_else(|| word.split('-').map(transliterate).collect::<Vec<_>>().join("-"))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Gamefa (owner 2026-12-22, playing Resident Evil: "it must write گریس, it was غریس"): English letters -> Persian ones, by
/// sound. `transliterate` is Arabic's: no گ, پ, چ or و for v there ("Grace" with غ, "Pete" with ب), long vowels for short.
pub fn transliterate_fa(word: &str) -> String {
    let w: Vec<char> = word.chars().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_lowercase()).collect();
    let n = w.len();
    let soft = |i: usize| i < n && matches!(w[i], 'e' | 'i' | 'y');
    // the "magic e": the vowel before the last consonant says its own name ("Grace", "Mike", "Pete")
    let magic = n >= 4 && w[n - 1] == 'e' && !is_vowel(w[n - 2]) && is_vowel(w[n - 3]) && !is_vowel(w[n - 4]);
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let (c, first, last) = (w[i], i == 0, i + 1 == n);
        let next = if last { ' ' } else { w[i + 1] };
        if !first && c == w[i - 1] && !is_vowel(c) {
            i += 1;
            continue;
        }
        let two = match (c, next) {
            ('s', 'h') => "ش",
            ('c', 'h') => "چ",
            ('t', 'h') => "ت",
            ('p', 'h') => "ف",
            ('k', 'h') => "خ",
            ('g', 'h') => "گ",
            ('c', 'k') => "ک",
            ('q', 'u') => "کو",
            ('o', 'o') | ('o', 'u') => "و",
            ('e', 'e') | ('e', 'a') | ('i', 'e') => if first { "ای" } else { "ی" },
            ('e', 'y') if i + 2 == n => "ی",
            ('a', 'i') | ('a', 'y') => if first { "ای" } else { "ی" },
            _ => "",
        };
        if !two.is_empty() {
            out.push_str(two);
            i += 2;
            continue;
        }
        if magic && i == n - 3 {
            out.push_str(match c {
                'i' | 'y' => "ای",
                'a' | 'e' => "ی",
                _ => "و",
            });
            i += 1;
            continue;
        }
        out.push_str(match c {
            'a' => if first { "آ" } else { "ا" },
            // a short e between consonants is not written, nor a silent last one
            'e' => if first { "ا" } else { "" },
            'i' => if first { "ای" } else { "ی" },
            'o' => if first { "او" } else { "و" },
            'u' => if first { "ا" } else { "ا" },
            'y' => "ی",
            'b' => "ب",
            'c' => if soft(i + 1) { "س" } else { "ک" },
            'd' => "د",
            'f' => "ف",
            'g' => if soft(i + 1) && !first { "ج" } else { "گ" },
            'h' => "ه",
            'j' => "ج",
            'k' | 'q' => "ک",
            'l' => "ل",
            'm' => "م",
            'n' => "ن",
            'p' => "پ",
            'r' => "ر",
            's' => "س",
            't' => "ت",
            'v' | 'w' => "و",
            'x' => "کس",
            'z' => "ز",
            _ => "",
        });
        i += 1;
    }
    out.replace("یی", "ی")
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

/// English letters -> Arabic letters, by sound ("dobbs" -> "دوبس", "lucia" -> "لوسيا").
pub fn transliterate(word: &str) -> String {
    let w: Vec<char> = word.chars().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_lowercase()).collect();
    let n = w.len();
    let soft = |i: usize| i < n && matches!(w[i], 'e' | 'i' | 'y');
    // a "magic e" ("Kyle", "Mike", "Kate", "Jones"): the vowel before the last consonant is long
    let magic = n >= 4 && w[n - 1] == 'e' && !is_vowel(w[n - 2]) && is_vowel(w[n - 3]) && (n < 4 || !is_vowel(w[n - 4]));
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let c = w[i];
        let next = if i + 1 < n { w[i + 1] } else { ' ' };
        // a doubled consonant is one sound
        if i > 0 && c == w[i - 1] && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u') {
            i += 1;
            continue;
        }
        let two: String = [c, next].iter().collect();
        let digraph = match two.as_str() {
            "sh" => Some("ش"),
            "ch" => Some("تش"),
            "th" => Some("ث"),
            "ph" => Some("ف"),
            "kh" => Some("خ"),
            "gh" => Some("غ"),
            "ck" => Some("ك"),
            "qu" => Some("كو"),
            "oo" | "ou" => Some("و"),
            "ee" | "ea" | "ie" => Some(if i == 0 { "إي" } else { "ي" }),
            "ai" | "ay" => Some(if i == 0 { "اي" } else { "اي" }),
            _ => None,
        };
        if let Some(d) = digraph {
            out.push_str(d);
            i += 2;
            continue;
        }
        let last = i + 1 == n;
        if magic && i == n - 3 {
            out.push_str(match c {
                'i' | 'y' => "اي",
                'a' => "اي",
                'o' => "و",
                _ => "و",
            });
            i += 1;
            continue;
        }
        let s = match c {
            'a' => if i == 0 { "ا" } else { "ا" },
            'e' => {
                if i == 0 {
                    "إ"
                } else if last {
                    "" // a silent final e ("Mike")
                } else {
                    "ي"
                }
            }
            'i' => if i == 0 { "إي" } else { "ي" },
            'o' => if i == 0 { "أو" } else { "و" },
            'u' => if i == 0 { "أو" } else { "و" },
            'y' => "ي",
            'b' => "ب",
            'c' => if soft(i + 1) { "س" } else { "ك" },
            'd' => "د",
            'f' => "ف",
            'g' => if soft(i + 1) { "ج" } else { "غ" },
            'h' => "ه",
            'j' => "ج",
            'k' => "ك",
            'l' => "ل",
            'm' => "م",
            'n' => "ن",
            'p' => "ب",
            'q' => "ك",
            'r' => "ر",
            's' => "س",
            't' => "ت",
            'v' => "ف",
            'w' => "و",
            'x' => "كس",
            'z' => "ز",
            _ => "",
        };
        out.push_str(s);
        i += 1;
    }
    // a medial short "e" written as ي between two consonants reads oddly long; keep it (it helps the
    // reader say the name) but never two ي in a row
    out.replace("يي", "ي")
}

/// The name in front of the translated sentence: "دوبس:" in the game's colour, then a space.
pub fn with_name(name_shown: &str, color: &str, mut segs: Segments) -> Segments {
    let mut out: Segments = vec![(format!("{name_shown}:"), Some(format!("{NAME_PREFIX}{color}"))), (" ".into(), None)];
    out.append(&mut segs);
    out
}

// --------------------------------------------------------------------------------- sound cues

/// Sound cues in square brackets, as GTA VI shows them with its sound subtitles on: "[rattling]" on a
/// line of its own or in front, "Donnie: [sigh] Fuck.", "Donnie: [laughs]". Kept apart like a speaker
/// name: only the sentence is translated and remembered, so the same line finds the same translation
/// with or without a cue; each cue is translated on its own and put back where it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cues {
    /// In front of everything ("[rattling] Donnie: …").
    pub before: Vec<String>,
    /// Right after the speaker name ("Donnie: [sigh] Fuck.").
    pub after_name: Vec<String>,
    /// Anywhere else: at the end, or inside the sentence.
    pub after: Vec<String>,
}

impl Cues {
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after_name.is_empty() && self.after.is_empty()
    }
}

/// The colour cues are drawn in: a soft grey, so they read as sounds, not speech.
pub const CUE_COLOR: &str = "#b9b9b9";

/// The line without its cues ("[sigh]" out of "Donnie: [sigh] Fuck." -> "Donnie: Fuck."), and the cues by
/// where they were. None when it has none.
pub fn take_cues(en: &str) -> Option<(Cues, String)> {
    let mut cues = Cues::default();
    let mut text = String::new();
    let mut rest = en;
    while let Some(open) = rest.find('[') {
        let Some(len) = rest[open..].find(']') else { break };
        let inner = rest[open + 1..open + len].trim();
        // (a cue is a few words of letters: anything else in brackets stays text)
        let is_cue = (1..=40).contains(&inner.chars().count())
            && inner.chars().any(|c| c.is_alphabetic())
            && inner.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '-' || c == '\'' || c == ',');
        if !is_cue {
            text.push_str(&rest[..open + len + 1]);
            rest = &rest[open + len + 1..];
            continue;
        }
        text.push_str(&rest[..open]);
        let before = text.trim();
        let tokens: Vec<&str> = before.split_whitespace().collect();
        if before.is_empty() {
            cues.before.push(inner.to_string());
        } else if crate::ocr::name_len(&tokens) == Some(tokens.len()) {
            cues.after_name.push(inner.to_string());
        } else {
            cues.after.push(inner.to_string());
        }
        text.push(' ');
        rest = &rest[open + len + 1..];
    }
    text.push_str(rest);
    if cues.is_empty() {
        return None;
    }
    Some((cues, text.split_whitespace().collect::<Vec<_>>().join(" ")))
}

/// Common cues as Arabic writes them (others go to the translator, which remembers them too).
const CUES_AR: &[(&str, &str)] = &[
    ("laughs", "يضحك"),
    ("laughing", "يضحك"),
    ("laughter", "ضحك"),
    ("chuckles", "يضحك بخفة"),
    ("chuckling", "يضحك بخفة"),
    ("giggles", "يقهقه"),
    ("sigh", "يتنهّد"),
    ("sighs", "يتنهّد"),
    ("gasp", "يشهق"),
    ("gasps", "يشهق"),
    ("groans", "يتأوّه"),
    ("groaning", "يتأوّه"),
    ("grunts", "يهمهم"),
    ("grunting", "يهمهم"),
    ("screams", "يصرخ"),
    ("screaming", "صراخ"),
    ("shouts", "يصيح"),
    ("shouting", "صياح"),
    ("yells", "يصيح"),
    ("coughs", "يسعل"),
    ("coughing", "سعال"),
    ("cries", "يبكي"),
    ("crying", "بكاء"),
    ("sobbing", "نحيب"),
    ("panting", "يلهث"),
    ("whispers", "يهمس"),
    ("whispering", "همس"),
    ("scoffs", "يسخر"),
    ("sniffs", "يستنشق"),
    ("clears throat", "يتنحنح"),
    ("exhales", "يزفر"),
    ("inhales", "يستنشق"),
    ("mumbles", "يتمتم"),
    ("mumbling", "تمتمة"),
    ("whistles", "يصفّر"),
    ("rattling", "قعقعة"),
    ("music playing", "موسيقى"),
    ("music", "موسيقى"),
    ("phone ringing", "رنين الهاتف"),
    ("phone buzzing", "اهتزاز الهاتف"),
    ("phone vibrates", "اهتزاز الهاتف"),
    ("siren wailing", "صفّارة إنذار"),
    ("sirens wailing", "صفّارات إنذار"),
    ("sirens", "صفّارات إنذار"),
    ("alarm blaring", "إنذار يدوّي"),
    ("gunshot", "إطلاق نار"),
    ("gunshots", "إطلاق نار"),
    ("gunfire", "إطلاق نار"),
    ("explosion", "انفجار"),
    ("engine revving", "هدير المحرك"),
    ("tires screeching", "صرير الإطارات"),
    ("tyres screeching", "صرير الإطارات"),
    ("door opens", "يُفتح الباب"),
    ("door closes", "يُغلق الباب"),
    ("knocking", "طرق"),
    ("footsteps", "خطوات"),
    ("crowd cheering", "هتاف الحشد"),
    ("cheering", "هتاف"),
    ("applause", "تصفيق"),
    ("dog barking", "نباح كلب"),
    ("beeping", "صفير"),
    ("static", "تشويش"),
    ("indistinct chatter", "أحاديث غير واضحة"),
    ("indistinct", "غير واضح"),
    ("slap", "صفعة"),
    ("thud", "ارتطام"),
    ("crash", "تحطّم"),
    ("muffled", "مكتوم"),
];

/// A cue in the target language from the built-in list (Arabic), or None (the translator then).
pub fn cue_in(lang: &str, cue: &str) -> Option<String> {
    if lang != "ar" {
        return None;
    }
    let low = cue.trim().trim_end_matches(|c: char| matches!(c, '.' | ',' | '!' | '?')).to_lowercase();
    CUES_AR.iter().find(|(en, _)| *en == low).map(|(_, ar)| ar.to_string())
}

/// One cue as drawn: in brackets, in the cue colour.
fn cue_seg(shown: &str) -> (String, Option<String>) {
    (format!("[{}]", shown.trim()), Some(format!("{NAME_PREFIX}{CUE_COLOR}")))
}

/// The cues put back around a translated line ([`with_name`] gave it its name first, `named` says
/// so): in front, right after the name, and at the end. `shown` = each cue as the target language
/// writes it, in the order of `before`, `after_name`, `after`.
pub fn with_cues(cues: &Cues, shown: &[String], named: bool, segs: Segments) -> Segments {
    let (b, n) = (cues.before.len(), cues.after_name.len());
    let mut out: Segments = Vec::new();
    for s in &shown[..b] {
        out.push(cue_seg(s));
        out.push((" ".into(), None));
    }
    let mut segs = segs.into_iter();
    if named && n > 0 {
        // the name and the space after it, then the cues
        if let Some(first) = segs.next() {
            out.push(first);
        }
        if let Some(space) = segs.next() {
            out.push(space);
        }
        for s in &shown[b..b + n] {
            out.push(cue_seg(s));
            out.push((" ".into(), None));
        }
    } else {
        for s in &shown[b..b + n] {
            out.push(cue_seg(s));
            out.push((" ".into(), None));
        }
    }
    out.extend(segs);
    for s in &shown[b + n..] {
        out.push((" ".into(), None));
        out.push(cue_seg(s));
    }
    // (a cue-only line: no space left dangling)
    while out.last().is_some_and(|(t, c)| c.is_none() && t.trim().is_empty()) {
        out.pop();
    }
    out
}

// ------------------------------------------------------------------------------- language tags

/// Languages the game's people speak in, as GTA VI tags the line ("In Spanish: …"), and how Arabic
/// says "in Spanish".
const LANGUAGES: &[(&str, &str)] = &[
    ("Spanish", "بالإسبانية"),
    ("Italian", "بالإيطالية"),
    ("French", "بالفرنسية"),
    ("Portuguese", "بالبرتغالية"),
    ("Russian", "بالروسية"),
    ("Chinese", "بالصينية"),
    ("Mandarin", "بالماندرين"),
    ("Cantonese", "بالكانتونية"),
    ("Japanese", "باليابانية"),
    ("Korean", "بالكورية"),
    ("German", "بالألمانية"),
    ("Creole", "بالكريولية"),
    ("Haitian Creole", "بالكريولية الهايتية"),
    ("Arabic", "بالعربية"),
    ("Hindi", "بالهندية"),
    ("Vietnamese", "بالفيتنامية"),
    ("Tagalog", "بالتاغالوغية"),
    ("Polish", "بالبولندية"),
    ("Greek", "باليونانية"),
    ("Hebrew", "بالعبرية"),
    ("Dutch", "بالهولندية"),
    ("Turkish", "بالتركية"),
    ("Persian", "بالفارسية"),
    ("Farsi", "بالفارسية"),
    ("Ukrainian", "بالأوكرانية"),
    ("Armenian", "بالأرمنية"),
    ("Patois", "بالباتوا"),
    ("Jamaican Patois", "بالباتوا الجامايكية"),
    ("Swahili", "بالسواحيلية"),
    ("Filipino", "بالفلبينية"),
    ("Albanian", "بالألبانية"),
    (UNKNOWN_LANGUAGE, ""),
];

/// The same in Persian.
const LANGUAGES_FA: &[(&str, &str)] = &[
    ("Spanish", "به اسپانیایی"),
    ("Italian", "به ایتالیایی"),
    ("French", "به فرانسوی"),
    ("Portuguese", "به پرتغالی"),
    ("Russian", "به روسی"),
    ("Chinese", "به چینی"),
    ("Mandarin", "به چینی"),
    ("Cantonese", "به کانتونی"),
    ("Japanese", "به ژاپنی"),
    ("Korean", "به کره‌ای"),
    ("German", "به آلمانی"),
    ("Creole", "به کریول"),
    ("Haitian Creole", "به کریول هائیتی"),
    ("Arabic", "به عربی"),
    ("Hindi", "به هندی"),
    ("Vietnamese", "به ویتنامی"),
    ("Tagalog", "به تاگالوگ"),
    ("Polish", "به لهستانی"),
    ("Greek", "به یونانی"),
    ("Hebrew", "به عبری"),
    ("Dutch", "به هلندی"),
    ("Turkish", "به ترکی"),
    ("Persian", "به فارسی"),
    ("Farsi", "به فارسی"),
    ("Ukrainian", "به اوکراینی"),
    ("Armenian", "به ارمنی"),
    ("Patois", "به پاتوا"),
    ("Jamaican Patois", "به پاتوای جامائیکا"),
    ("Swahili", "به سواحیلی"),
    ("Filipino", "به فیلیپینی"),
    ("Albanian", "به آلبانیایی"),
    (UNKNOWN_LANGUAGE, ""),
];

/// The game's tag for a language nobody knows ("Unknown Language: …"): in Arabic only the speech
/// is shown, no tag (as the reviewed lines do).
pub const UNKNOWN_LANGUAGE: &str = "Unknown Language";

/// "In Spanish: Bro, I'm telling you…" -> ("Spanish", "Bro, I'm telling you…"): the language the line
/// is spoken in, kept apart so the sentence is translated (and remembered) on its own. A misread
/// language ("Spahiyh") is matched to the nearest known one.
pub fn language_tag(en: &str) -> Option<(String, &str)> {
    if let Some(sentence) = en.strip_prefix("Unknown Language:").map(str::trim_start) {
        return (sentence.chars().filter(|c| c.is_alphabetic()).count() >= 2).then(|| (UNKNOWN_LANGUAGE.to_string(), sentence));
    }
    let rest = en.strip_prefix("In ")?;
    let colon = rest.find(':')?;
    let lang = &rest[..colon];
    let words: Vec<&str> = lang.split_whitespace().collect();
    let capitalised = |w: &&str| w.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && w.chars().all(char::is_alphabetic);
    if words.is_empty() || words.len() > 2 || !words.iter().all(capitalised) {
        return None;
    }
    let sentence = rest[colon + 1..].trim_start();
    if sentence.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return None;
    }
    let names = || LANGUAGES.iter().map(|(en, _)| *en);
    let known = names()
        .find(|k| k.eq_ignore_ascii_case(lang))
        .or_else(|| names().filter(|k| closeness(k, lang) >= 0.7).max_by(|a, b| closeness(a, lang).total_cmp(&closeness(b, lang))));
    Some((known.unwrap_or(lang).to_string(), sentence))
}

/// "In Spanish:" in the target language when the app knows it (Arabic), else None: translate it.
pub fn language_in(lang: &str, language: &str) -> Option<String> {
    // (Gamefa, F175: «به زبان اسپانیایی» without its colon ran into the sentence, and waited for the translator)
    if lang == "fa" {
        return LANGUAGES_FA.iter().find(|(en, _)| *en == language).map(|(_, fa)| if fa.is_empty() { String::new() } else { format!("{fa}:") });
    }
    if lang != "ar" {
        return None;
    }
    LANGUAGES.iter().find(|(en, _)| *en == language).map(|(_, ar)| if ar.is_empty() { String::new() } else { format!("{ar}:") })
}

/// The tag in front of the translated sentence (plain text, like the game's); an empty tag (an
/// unknown language, in Arabic): the sentence alone.
pub fn with_language(tag_shown: &str, mut segs: Segments) -> Segments {
    if tag_shown.trim().is_empty() {
        return segs;
    }
    let mut out: Segments = vec![(format!("{} ", tag_shown.trim()), None)];
    out.append(&mut segs);
    out
}

// ------------------------------------------------------------------- names and tags read loosely

/// A "Name:" in front however the OCR read it ("San4San:", "|ason:", "lucia:", "Lucia :",
/// "Jason:Hey"): one to three words before a colon, 24 characters at most, something after it.
/// (the name as read, the rest). Taken only for a name the app knows (`loose_known`) or a rest it
/// knows (the caller's memory, as `plain_name`): "Listen up: we go now." is a sentence.
pub fn loose_name(line: &str) -> Option<(&str, &str)> {
    let colon = line.find(':')?;
    let (name, rest) = (line[..colon].trim(), line[colon + 1..].trim_start());
    let words = name.split_whitespace().count();
    // (not a sentence going on before the colon)
    let sentence = name.contains(['?', '"']) || name.contains(". ") || name.contains("! ");
    (colon <= 24 && (1..=3).contains(&words) && !sentence && rest.chars().filter(|c| c.is_alphabetic()).count() >= 2).then_some((name, rest))
}

/// A name as the OCR misreads it, made plain: lower case, 4→a, 0→o, 1 | !→l, 5→s, rn→m; only
/// letters, spaces, apostrophes and hyphens kept.
fn unconfused(name: &str) -> String {
    crate::ocr::plain_marks(name)
        .to_lowercase()
        .replace("rn", "m")
        .chars()
        .map(|c| match c {
            '4' => 'a',
            '0' => 'o',
            '1' | '|' | '!' => 'l',
            '5' => 's',
            c => c,
        })
        .filter(|c| c.is_alphabetic() || matches!(c, ' ' | '\'' | '-'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// One of the game's speakers (KNOWN, the list), a garbled reading matched to the nearest at 75 % or
/// more: the name as the list has it, each word capitalised ("|ason" -> "Jason").
pub fn known_name(read: &str) -> Option<String> {
    let low = unconfused(read);
    if low.chars().filter(|c| c.is_alphabetic()).count() < 3 {
        return None;
    }
    let fold = |s: &str| s.replace("rn", "m");
    let names = KNOWN.iter().map(|(en, _)| *en).chain(NAMES_AR.keys().map(String::as_str));
    // (the first of the best: the main people, then the list)
    let (score, best) = names.map(|en| (closeness(&fold(en), &low), en)).fold(None, |b: Option<(f64, &str)>, x| if b.is_none_or(|b| x.0 > b.0) { Some(x) } else { b })?;
    (score >= 0.75).then(|| {
        best.split(' ')
            .map(|w| {
                let mut cs = w.chars();
                cs.next().map(|f| f.to_uppercase().chain(cs).collect::<String>()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
    })
}

/// The letters of a name the app doesn't know, its misread digits and marks made letters ("San4San"
/// -> "Sanasan"): what's written in front when nothing better is known.
pub fn letters_only(read: &str) -> Option<String> {
    let low = unconfused(read);
    let mut cs = low.chars().filter(|c| c.is_alphabetic() || *c == ' ');
    let first = cs.next()?;
    let name: String = first.to_uppercase().chain(cs).collect();
    (name.chars().filter(|c| c.is_alphabetic()).count() >= 2).then_some(name)
}

/// What a loose prefix is, when the app knows it: a language tag or one of the game's speakers.
#[derive(Debug, PartialEq)]
pub enum Tag {
    Name(String),
    Language(String),
}

/// A garbled "In Italian:" ("Elli Italian:", "In ltalian:", "Unknown Langu4ge:"): the language.
fn loose_language(read: &str) -> Option<String> {
    let low = unconfused(read);
    let words: Vec<&str> = low.split(' ').collect();
    let mut best: Option<(f64, &str)> = None;
    for (en, _) in LANGUAGES {
        let lang = en.to_lowercase();
        let mut s = closeness(&low, &format!("in {lang}"));
        if *en == UNKNOWN_LANGUAGE {
            s = s.max(closeness(&low, &lang));
        }
        // ("In" misread, the language whole: "Elli Italian")
        let n = lang.split(' ').count();
        if words.len() == n + 1 && words[0].chars().count() <= 4 && closeness(&words[1..].join(" "), &lang) >= 0.85 {
            s = s.max(0.9);
        }
        if s >= 0.75 && best.is_none_or(|(b, _)| s > b) {
            best = Some((s, en));
        }
    }
    best.map(|(_, en)| en.to_string())
}

/// A loose prefix the app knows (see `loose_name`): the language of a tag, or the speaker.
pub fn loose_known(line: &str) -> Option<(Tag, &str)> {
    let (name, rest) = loose_name(line)?;
    if let Some(l) = loose_language(name) {
        return Some((Tag::Language(l), rest));
    }
    known_name(name).map(|n| (Tag::Name(n), rest))
}

/// "In Spanish: …" as `language_tag` reads it, or garbled ("Elli Italian: …", "Unknown Language: …").
pub fn any_language_tag(en: &str) -> Option<(String, &str)> {
    language_tag(en).or_else(|| match loose_known(en)? {
        (Tag::Language(l), rest) => Some((l, rest)),
        _ => None,
    })
}

/// 0..1 likeness of two words (1 - edit distance / longer length), case-insensitive.
pub(crate) fn closeness(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    1.0 - prev[b.len()] as f64 / a.len().max(b.len()).max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gold() -> Vec<(String, String)> {
        vec![("Dobbs:".into(), "#ffd69f".into())]
    }

    #[test]
    fn a_coloured_name_is_split_off() {
        let (name, color, rest) = split("Dobbs: Not to be annoying, can you fix my leg?", &gold()).unwrap();
        assert_eq!((name.as_str(), color.as_str(), rest), ("Dobbs", "#ffd69f", "Not to be annoying, can you fix my leg?"));
    }

    #[test]
    fn a_coloured_speaker_whose_colon_the_ocr_lost_is_split_off() {
        // "Local: What is wrong with you?" read "Local. What…" or "Local What…" (the pale name read on its
        // own): it went whole to the translator ("محلي، ما خطبك؟")
        let ph = vec![("Local".to_string(), "#d98cff".to_string())];
        for en in ["Local. What is wrong with you?", "Local What is wrong with you?"] {
            let (name, color, rest) = split(en, &ph).unwrap();
            assert_eq!((name.as_str(), color.as_str(), rest), ("Local", "#d98cff", "What is wrong with you?"));
        }
        // a coloured word at the start that isn't one of the game's speakers: no name
        let ph = vec![("Careful".to_string(), "#ff0".to_string())];
        assert!(split("Careful. It's hot.", &ph).is_none());
        // the name's letters starting a longer word: no name
        let ph = vec![("Local".to_string(), "#d98cff".to_string())];
        assert!(split("Locally grown, they said.", &ph).is_none());
    }

    #[test]
    fn a_name_coloured_without_its_colon_is_split_off() {
        // the game's colour stopped before the colon: the line went whole to the translator
        // ("أندرو) طالما…") and the name came out uncoloured
        let ph = vec![("Andrew".to_string(), "#7fc8ff".to_string())];
        let (name, color, rest) = split("Andrew: As long as it's under a thousand.", &ph).unwrap();
        assert_eq!((name.as_str(), color.as_str(), rest), ("Andrew", "#7fc8ff", "As long as it's under a thousand."));
        let ph = vec![("Real Dimez".to_string(), "#c8a0ff".to_string())];
        assert_eq!(split("Real Dimez: Yo.", &ph).unwrap().0, "Real Dimez");
        let ph = vec![("Stefanie".to_string(), "#ffb0d0".to_string())];
        assert_eq!(split("Stefanie: So it wasn't premeditated?", &ph).unwrap().1, "#ffb0d0");
        // another word coloured, not the name: no name
        let ph = vec![("premeditated".to_string(), "#ff0".to_string())];
        assert!(split("Stefanie: So it wasn't premeditated?", &ph).is_none());
    }

    #[test]
    fn a_two_word_name_is_split_off() {
        let ph = vec![("Real Dimez:".to_string(), "#c8a0ff".to_string())];
        let (name, color, rest) = split("Real Dimez: Yo, what's up?", &ph).unwrap();
        assert_eq!((name.as_str(), color.as_str(), rest), ("Real Dimez", "#c8a0ff", "Yo, what's up?"));
        assert_eq!(name_in("ar", "Real Dimez", None), "ريال دايمز");
        assert_eq!(name_in("ar", "Officer Jason", None), "الضابط جيسون");
        assert_eq!(without_name("Officer Smith: Hands up!"), Some("Hands up!"));
        // a colon later in a sentence is not a name
        assert!(without_name("Listen up: we go now.").is_none());
        assert!(without_name("Hey Jason, come: now").is_none());
    }

    #[test]
    fn a_language_tag_is_kept_apart() {
        assert_eq!(language_tag("In Italian: Go, go, go."), Some(("Italian".to_string(), "Go, go, go.")));
        assert_eq!(language_tag("In Spahiyh: One coffee, please."), Some(("Spanish".to_string(), "One coffee, please.")));
        assert_eq!(language_tag("In Haitian Creole: Let's go."), Some(("Haitian Creole".to_string(), "Let's go.")));
        assert_eq!(language_in("ar", "Italian").as_deref(), Some("بالإيطالية:"));
        assert!(language_tag("In time: we go").is_none());
        assert!(language_tag("In the end, it's fine.").is_none());
        assert_eq!(without_name("In Spanish: Hola."), Some("Hola."));
        let segs = with_language("بالإيطالية:", vec![("هيا، هيا، هيا.".into(), None)]);
        assert_eq!(segs[0].0, "بالإيطالية: ");
    }

    #[test]
    fn a_garbled_name_or_tag_in_front_is_read_loosely() {
        assert_eq!(loose_name("San4San: Where you at?"), Some(("San4San", "Where you at?")));
        assert_eq!(loose_name("Jason:Hey, wait."), Some(("Jason", "Hey, wait.")));
        assert_eq!(loose_name("Lucia : Get in."), Some(("Lucia", "Get in.")));
        assert!(loose_name("Okay. So what I need is: this.").is_none());
        assert!(loose_name("A very long sentence before a colon: no.").is_none());
        // one of the game's people, misread
        assert_eq!(loose_known("|ason: Get in the car."), Some((Tag::Name("Jason".into()), "Get in the car.")));
        assert_eq!(loose_known("lucia: Get in the car."), Some((Tag::Name("Lucia".into()), "Get in the car.")));
        assert_eq!(without_name("|ason: Get in the car."), Some("Get in the car."));
        assert_eq!(without_name("Lucia : Get in the car."), Some("Get in the car."));
        assert_eq!(sentence_of("lucia: Get in the car."), "Get in the car.");
        // not a name it knows: left to the caller (its memory knowing the rest)
        assert!(loose_known("San4San: Where you at?").is_none());
        assert_eq!(letters_only("San4San").as_deref(), Some("Sanasan"));
        assert!(without_name("Listen up: we go now.").is_none());
        // a garbled language tag: the language, shown as the app writes it
        assert_eq!(any_language_tag("Elli Italian: Are you cra- It's a pet!"), Some(("Italian".to_string(), "Are you cra- It's a pet!")));
        assert_eq!(any_language_tag("In ltalian: Go."), Some(("Italian".to_string(), "Go.")));
        assert_eq!(any_language_tag("Unknown Language: Hey."), Some((UNKNOWN_LANGUAGE.to_string(), "Hey.")));
        assert_eq!(any_language_tag("Unkn0wn Languaqe: Hey."), Some((UNKNOWN_LANGUAGE.to_string(), "Hey.")));
        assert_eq!(without_name("Elli Italian: Are you crazy?"), Some("Are you crazy?"));
        assert!(plain_name("Elli Italian: Are you crazy?").is_none(), "a tag is not a name");
        assert_eq!(language_in("ar", "Spanish").as_deref(), Some("بالإسبانية:"));
        assert_eq!(language_in("ar", "Filipino").as_deref(), Some("بالفلبينية:"));
        // an unknown language: only the speech
        let tag = language_in("ar", UNKNOWN_LANGUAGE).unwrap();
        assert_eq!(with_language(&tag, vec![("مرحبًا.".into(), None)]), vec![("مرحبًا.".to_string(), None)]);
    }

    #[test]
    fn a_white_label_is_not_a_name() {
        assert!(split("Tip: Hold L2 to aim.", &[]).is_none());
        assert!(split("Not to be annoying: fine.", &gold()).is_none());
    }

    #[test]
    fn dots_by_a_name_are_dropped() {
        let ph = vec![("Lucia.:".to_string(), "#ffd69f".to_string())];
        assert_eq!(split("Lucia.: Let's go.", &ph).unwrap().0, "Lucia");
        assert_eq!(name_in("ar", "Lucia", Some("لوسيا.".into())), "لوسيا");
        assert_eq!(name_in("ar", "Dobbs", Some("دوبس..".into())), "دوبس");
        assert_eq!(name_in("ar", "Dobbs", Some("دوبس، هيا بنا.".into())), "دوبس");
        assert_eq!(plain_name("Jason..: Hold up."), Some(("Jason".to_string(), "Hold up.")));
        assert!(plain_name("In Spanish: Hola, amigo.").is_none());
        assert!(is_known("Jason") && !is_known("Tip"));
    }

    #[test]
    fn sound_cues_are_kept_apart() {
        let (c, rest) = take_cues("[rattling] Donnie: Hell nah, she's good We're good!").unwrap();
        assert_eq!((c.before.clone(), rest.as_str()), (vec!["rattling".to_string()], "Donnie: Hell nah, she's good We're good!"));
        let (c, rest) = take_cues("Donnie: [sigh] Fuck.").unwrap();
        assert_eq!((c.after_name.clone(), rest.as_str()), (vec!["sigh".to_string()], "Donnie: Fuck."));
        let (c, rest) = take_cues("Donnie: [laughs]").unwrap();
        assert_eq!((c.after_name.clone(), rest.as_str()), (vec!["laughs".to_string()], "Donnie:"));
        let (c, rest) = take_cues("We're good! [laughs]").unwrap();
        assert_eq!((c.after.clone(), rest.as_str()), (vec!["laughs".to_string()], "We're good!"));
        assert!(take_cues("Hold [1] to aim").is_none(), "not a cue: no letters");
        assert!(take_cues("No cues here.").is_none());
        assert_eq!(cue_in("ar", "Laughs"), Some("يضحك".to_string()));
        assert_eq!(cue_in("hi", "laughs"), None);
        // put back: in front, after the name, at the end
        assert_eq!(gamefa_color("Lucia", "#ffffff"), "#ff5c5c");
        assert_eq!(gamefa_color("JASQN", PLAIN_NAME_COLOR), "#ffd25a");
        assert_eq!(gamefa_color("Dobbs", "#ffd69f"), "#ffd69f");
        assert!(GAMEFA_OTHER.contains(&gamefa_color("Dobbs", PLAIN_NAME_COLOR).as_str()));
        let segs = with_name("دوني", "#ffd69f", vec![("تبًا.".into(), None)]);
        let c = Cues { before: vec!["rattling".into()], after_name: vec!["sigh".into()], after: vec![] };
        let out = with_cues(&c, &["قعقعة".into(), "يتنهّد".into()], true, segs);
        let text: String = out.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(text, "[قعقعة] دوني: [يتنهّد] تبًا.");
        assert_eq!(out[0].1.as_deref(), Some("name:#b9b9b9"));
    }

    #[test]
    fn a_name_with_an_apostrophe_is_split_off() {
        // the OCR reads the apostrophe curly, or the name in two at it: the whole line went to the
        // translator, and the name came out missing or mangled
        for en in ["Dre'Quan: Yo, where you at?", "Dre’Quan: Yo, where you at?", "Dre' Quan: Yo, where you at?", "Dre ’Quan: Yo, where you at?"] {
            let (name, rest) = plain_name(en).unwrap_or_else(|| panic!("{en}"));
            assert_eq!((name.as_str(), rest), ("Dre'Quan", "Yo, where you at?"), "{en}");
            assert!(is_known(&name));
            assert_eq!(name_in("ar", &name, None), "دريكوان");
        }
        // coloured, the colour phrase read with the other apostrophe
        let ph = vec![("Dre'Quan:".to_string(), "#9fd0ff".to_string())];
        let (name, color, rest) = split("Dre’Quan: Yo, where you at?", &ph).unwrap();
        assert_eq!((name.as_str(), color.as_str(), rest), ("Dre'Quan", "#9fd0ff", "Yo, where you at?"));
        let ph = vec![("Dre’Quan".to_string(), "#9fd0ff".to_string())];
        assert_eq!(split("Dre’Quan. Yo, where you at?", &ph).unwrap().2, "Yo, where you at?");
        assert_eq!(without_name("Dre’Quan: Yo."), Some("Yo."));
        let ph = vec![("Dre’Quan:".to_string(), "#9fd0ff".to_string()), ("Vice City".to_string(), "#ff0".to_string())];
        assert_eq!(phrases_without(&ph, "Dre'Quan"), vec![("Vice City".to_string(), "#ff0".to_string())]);
        // misreadings of the name: still him
        for n in ["DreQuan", "Dre'Quen", "Dre’Ouan", "Dre-Quan"] {
            assert_eq!(name_in("ar", n, None), "دريكوان", "{n}");
            assert!(is_known(n), "{n}");
        }
        // a short name a letter off is not taken for one of them
        assert!(!is_known("Brain") && !is_known("Lama") && !is_known("Roxi"));
        assert_eq!(name_in("hi", "Dre’Quan", None), "Dre'Quan");
    }

    #[test]
    fn a_name_with_a_hyphen_is_split_off() {
        // the OCR reads the hyphen as a dash, or the name in two at it: the whole line went to the
        // translator, and the name came out missing or mangled
        for en in [
            "Bae-Luxe: Hey girl.",
            "Bae–Luxe: Hey girl.",
            "Bae—Luxe: Hey girl.",
            "Bae‐Luxe: Hey girl.",
            "Bae- Luxe: Hey girl.",
            "Bae -Luxe: Hey girl.",
            "Bae - Luxe: Hey girl.",
            "Bae – Luxe: Hey girl.",
        ] {
            let (name, rest) = plain_name(en).unwrap_or_else(|| panic!("{en}"));
            assert_eq!((name.as_str(), rest), ("Bae-Luxe", "Hey girl."), "{en}");
            assert!(is_known(&name));
            assert_eq!(name_in("ar", &name, None), "بي-لوكس");
            assert_eq!(name_in("hi", &name, None), "Bae-Luxe");
        }
        // a name the lists don't have: kept whole, spelt out by its parts
        assert_eq!(plain_name("Mary–Jo: Hey."), Some(("Mary-Jo".to_string(), "Hey.")));
        assert_eq!(name_in("ar", "Mary-Jo", None), "ماري-جو");
        // coloured, the colour phrase read with the other dash
        let ph = vec![("Bae-Luxe:".to_string(), "#ff9fd0".to_string())];
        let (name, color, rest) = split("Bae–Luxe: Hey girl.", &ph).unwrap();
        assert_eq!((name.as_str(), color.as_str(), rest), ("Bae-Luxe", "#ff9fd0", "Hey girl."));
        let ph = vec![("Bae – Luxe:".to_string(), "#ff9fd0".to_string())];
        assert_eq!(split("Bae – Luxe: Hey girl.", &ph).unwrap().0, "Bae-Luxe");
        assert_eq!(without_name("Bae - Luxe: Hey girl."), Some("Hey girl."));
        let ph = vec![("Bae–Luxe:".to_string(), "#ff9fd0".to_string()), ("Vice City".to_string(), "#ff0".to_string())];
        assert_eq!(phrases_without(&ph, "Bae-Luxe"), vec![("Vice City".to_string(), "#ff0".to_string())]);
        // a dash later in a sentence is not a name
        assert!(without_name("Wait - stop: now.").is_none());
        assert!(plain_name("- Jason: Hey.").is_none());
    }

    #[test]
    fn a_two_part_name_without_its_colon_is_split_off() {
        // read from the game (Live translations): the apostrophe and the colon both lost, the name's
        // colour on one part or none; each went whole to the translator ("(دري كوان) سنتولى الأمر…")
        let dre = |p: &str| vec![(p.to_string(), "#eeff8b".to_string())];
        let cases: [(&str, Vec<(String, String)>, &str, &str); 6] = [
            ("Dre Quan A'ight, we gonna take it from the hook, alight?", dre("Dre"), "#eeff8b", "A'ight, we gonna take it from the hook, alight?"),
            ("Dre Quan Hey cue It up", dre("Quan"), "#eeff8b", "Hey cue It up"),
            ("Dre Quan Alright line It up from the hook man", dre("Dre Quan"), "#eeff8b", "Alright line It up from the hook man"),
            ("Dre Quan Alright lock It In", vec![], PLAIN_NAME_COLOR, "Alright lock It In"),
            ("Dre so we gonna lock that one in, aiight?", dre("Dre"), "#eeff8b", "so we gonna lock that one in, aiight?"),
            ("DreQuan Yo, where you at?", vec![], PLAIN_NAME_COLOR, "Yo, where you at?"),
        ];
        for (en, ph, color, rest) in cases {
            let (name, c, r) = split(en, &ph).unwrap_or_else(|| panic!("{en}"));
            assert_eq!((name.as_str(), c.as_str(), r), ("Dre'Quan", color, rest), "{en}");
        }
        assert_eq!(split("Bae Luxe: Hey girl.", &[("Bae Luxe:".to_string(), "#f0f".to_string())]).unwrap().0, "Bae-Luxe");
        assert_eq!(split("Bae Luxe Hey girl.", &[]).unwrap().0, "Bae-Luxe");
        // the same sentence with or without the name, for the memory and the readings' comparison
        assert_eq!(without_name("Dre Quan so we gonna lock that one in"), Some("so we gonna lock that one in"));
        assert_eq!(plain_name("Dre Quan: Yo, what's up?"), Some(("Dre'Quan".to_string(), "Yo, what's up?")));
        assert_eq!(name_in("ar", "Dre'Quan", None), "دريكوان");
        // "Dre" alone, not coloured as a name: a word of the line, not him
        assert!(split("Dre so we gonna lock that one in", &[]).is_none());
        assert!(split("Dre so we gonna lock that one in", &dre("lock")).is_none());
        // a name's part inside a sentence is not a name
        assert!(split("Yo Dre Quan, come here.", &[]).is_none());
        assert!(without_name("We gonna call Dre Quan later.").is_none());
    }

    #[test]
    fn a_role_is_translated() {
        assert_eq!(name_in("ar", "Cop", None), "الشرطي");
        assert_eq!(name_in("ar", "Prison Guard", None), "حارس السجن");
        assert_eq!(name_in("ar", "Officer Smith", None), "الضابط سميث");
        // "The Man" was spelt out as "ذ مان"
        assert_eq!(name_in("ar", "The Man", None), "الرجل");
        assert_eq!(name_in("ar", "The Guard", None), "الحارس");
        assert_eq!(name_in("ar", "Guard 2", None), "الحارس 2");
        assert!(!name_in("ar", "The Zorrusso", None).contains('ذ'));
        // a name the list has wins over a downloaded line of the same text (a line of dialogue)
        assert_eq!(name_in("ar", "Mother", Some("يا ابن...".into())), "الأم");
        assert_eq!(name_in("ar", "Local", Some("محلي!".into())), "أحد السكان");
        // OCR misreadings of the main people
        assert_eq!(name_in("ar", "Luqia", None), "لوسيا");
        assert_eq!(name_in("ar", "Jasen", None), "جيسون");
        // a white "Tip:" is never taken for a speaker
        assert!(!is_known("Tip"));
        assert!(is_known("Stranger"));
        assert!(is_role("Cop") && is_role("Officer Smith") && !is_role("Dobbs"));
    }

    #[test]
    fn names_in_persian() {
        for (en, fa) in [("Tyrone", "تایرون"), ("Conductor", "مأمور قطار"), ("Local", "اهل محل"), ("Hairdresser", "آرایشگر"), ("Dook", "دوک"), ("Guard 2", "نگهبان 2"), ("Jason", "جیسون"), ("Dre’Quan", "دریکوان")] {
            assert_eq!(name_in("fa", en, Some("چیز دیگه".into())), fa, "{en}");
        }
        // (owner 2026-12-22, Resident Evil Requiem: غریس; every name not in the lists by its sound, in Persian's own letters)
        for (en, fa) in [("Grace", "گریس"), ("GRACE", "گریس"), ("Grace Ashcroft", "گریس اشکرافت"), ("Leon", "لئون"), ("Kratos", "کریتوس"), ("Gregor", "گرگور"), ("Pavel", "پاول"),
            ("Mitch", "میتچ"), ("Peggy", "پگی"), ("Kenton", "کنتون"), ("Vince", "وینس")] {
            let got = name_in("fa", en, None);
            assert!(!got.contains(['غ', 'ي', 'ك', 'إ', 'أ']), "{en}: {got}");
            if en != "Mitch" {
                assert_eq!(got, fa, "{en}");
            }
        }
        assert_eq!(language_in("fa", "Spanish").as_deref(), Some("به اسپانیایی:"));
        assert!(LANGUAGES.iter().all(|(en, _)| LANGUAGES_FA.iter().any(|(f, _)| f == en)));
    }

    #[test]
    fn names_in_arabic_letters() {
        assert_eq!(name_in("ar", "Dobbs", None), "دوبس");
        assert_eq!(name_in("ar", "Lucia", None), "لوسيا");
        assert_eq!(name_in("ar", "Jason", None), "جيسون");
        // (a name the list doesn't have: the downloaded translation of it)
        assert_eq!(name_in("ar", "Zorvath", Some("زورفاث".into())), "زورفاث");
        assert_eq!(name_in("hi", "Dobbs", None), "Dobbs");
        // (a name written already stays as it is: a page read again kept its line, and "بي-لوكس" came back as "-")
        assert_eq!(name_in("ar", "Bae-Luxe", None), "بي-لوكس");
        for done in ["بي-لوكس", "دريكوان", "جيسون"] {
            assert_eq!(name_in("ar", done, None), done);
        }
        assert_eq!(transliterate("dennis"), "دينيس");
        assert_eq!(transliterate("bobby"), "بوبي");
        assert_eq!(transliterate("kyle"), "كايل");
        assert_eq!(transliterate("kenton"), "كينتون");
        assert_eq!(transliterate("shirley"), "شيرلي");
        assert_eq!(transliterate("peggy"), "بيغي");
    }

    #[test]
    fn the_name_goes_in_front_in_its_colour() {
        let segs = with_name("دوبس", "#ffd69f", vec![("هل يمكنك إصلاح ساقي؟".into(), None)]);
        assert_eq!(segs[0], ("دوبس:".to_string(), Some("name:#ffd69f".to_string())));
        assert_eq!(phrases_without(&gold(), "Dobbs"), Vec::<(String, String)>::new());
    }
}

#[cfg(test)]
mod bare_name_tests {
    use super::*;
    use crate::ocr::Word;

    fn words(lines: &[&str]) -> Vec<Word> {
        let mut out = Vec::new();
        for (l, line) in lines.iter().enumerate() {
            for (i, w) in line.split(' ').enumerate() {
                out.push(Word { text: w.into(), rect: (i as u32 * 60, l as u32 * 40, 50, 30), line: l as u32 });
            }
        }
        out
    }

    /// F212: a name with no colon gets one; a sentence that only begins with a name is left as it is.
    #[test]
    fn f212_a_name_without_its_colon() {
        for (game, line, want) in [
            ("rdr2", "Hosea When I die, I just want to be buried with friends.", "Hosea: When I die, I just want to be buried with friends."),
            ("rdr2", "Deputy You can't have it.", "Deputy: You can't have it."),
            ("rdr2", "Miss Grimshaw Get up, you lazy lot!", "Miss Grimshaw: Get up, you lazy lot!"),
            ("rdr2", "Dutch …We need money.", "Dutch: …We need money."),
            ("cyberpunk", "Dexter Would you rather live in peace", "Dexter: Would you rather live in peace"),
            ("cyberpunk", "El Gallo How am I supposed to fix it", "El Gallo: How am I supposed to fix it"),
            ("cyberpunk", "V What's going on?", "V: What's going on?"),
            ("crimson", "Octavius He who breaks the chains of convention seeks the truth.", "Octavius: He who breaks the chains of convention seeks the truth."),
            ("crimson", "White Crow All will become clear in time.", "White Crow: All will become clear in time."),
        ] {
            let mut w = words(&[line, "And the second line."]);
            assert!(colon_after_name(game, &mut w), "{line}");
            assert_eq!(crate::ocr::clean(&w), format!("{want} And the second line."));
        }
        for (game, line) in [
            ("rdr2", "Hosea: When I die, I just want to be buried."),
            ("rdr2", "Arthur Morgan is a wanted man."),
            ("rdr2", "John Marston's wife is here."),
            ("rdr2", "Arthur, You should go."),
            ("rdr2", "Dutch has a plan."),
            ("rdr2", "Sheriff Gray wants to see you."),
            ("rdr2", "Uncle Tacitus wrote to us."),
            ("rdr2", "My God, wouldn't it been easier just to shoot them?"),
            ("cyberpunk", "Johnny Silverhand died in 2023."),
            ("witcher3", "Geralt We are not done."),
            ("gta6", "Hosea When I die"),
            ("rdr2", "Hosea"),
        ] {
            assert!(!colon_after_name(game, &mut words(&[line])), "{line}");
        }
    }

    #[test]
    fn phantom_blade_zeros_name_line() {
        for (name, fa) in [("Lei Dang", "لی دانگ"), ("Soul", "سول"), ("Seventh Elder of the Eleven", ""), ("Mu Xiaokui", "مو شیائوکوی")] {
            let mut w = words(&[name, "It's our last fight. Let's make it count.", "Come on!"]);
            let short = name.split(' ').count() <= 4;
            assert_eq!(colon_after_name("pbz", &mut w), short, "{name}");
            if short {
                assert_eq!(crate::ocr::clean(&w), format!("{name}: It's our last fight. Let's make it count. Come on!"));
                assert_eq!(name_in("fa", name, None), fa);
            }
        }
        for lines in [&["Even if I live for only sixty-six days,", "I want to live as a real person."][..], &["Soul"][..], &["Run!", "Now!"][..]] {
            assert!(!colon_after_name("pbz", &mut words(lines)), "{lines:?}");
        }
    }

    #[test]
    fn f212_the_new_games_names_in_persian() {
        for (en, fa) in [("Johnny", "جانی"), ("V", "وی"), ("Panam", "پانام"), ("El Gallo", "ال گایو"), ("Dollman", "دالمن"), ("Higgs", "هیگز"), ("Hosea", "هوزیا")] {
            assert_eq!(name_in("fa", en, None), fa, "{en}");
        }
        for (en, fa) in [("Lt. West", "ستوان وست"), ("Price", "پرایس"), ("Laswell", "لاسول"), ("Al-Khatib", "الخطیب"), ("Pax Spokesperson", "پکس سخنگو"), ("Gecko", "گکو"), ("Soap", "سوپ")] {
            assert_eq!(name_in("fa", en, None), fa, "{en}");
        }
        for (en, fa) in [("Henry", "هنری"), ("Innkeeper Betty", "مهمان‌خانه‌دار بتی"), ("Hans Capon", "هانس کاپون"), ("Kliff", "کلیف"), ("White Crow", "کلاغ سفید"), ("Barden Middler", "باردن میدلر")] {
            assert_eq!(name_in("fa", en, None), fa, "{en}");
        }
        assert_eq!(plain_name("V: What's going on?"), Some(("V".to_string(), "What's going on?")));
        assert!(plain_name("I: What's going on?").is_none());
        assert!(is_label("Objective") && !is_label("Kratos"));
    }
}
