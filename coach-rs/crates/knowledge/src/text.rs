//! Text normalisation and lexicons. Python `draft_search.py` lines 71-237:
//! `fold` (123: strip Vietnamese diacritics, đ->d, lowercase), `compact` (131), `clean` (139:
//! strip `<tags>` and `{{placeholders}}`), `tokens` (145), `STOP` words (149), `SYNONYMS` (155),
//! `MECH` regex table (173) + `mechanics_of` (195), `TAG_VI` (203), `ROLE_VI` (205),
//! `ROLE_ALIASES` (75), `EXTRA_ALIASES` (225), `_ROLE_TABLE` (210), `_as_role` (532).
//!
//! The same `fold` is used by `lc-aram` (aram_mayhem.fold, line 86); keep one implementation here
//! only if both behave identically; otherwise each crate keeps its own (compare golden outputs).

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::fold_table::{FOLD_TABLE, MN_RANGES};

/// Python `ROLES` (line 74).
pub const ROLES: [&str; 5] = ["TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY"];

/// Python `ROLE_ALIASES` (line 75).
pub const ROLE_ALIASES: &[(&str, &str)] = &[
    ("top", "TOP"), ("duong tren", "TOP"), ("jungle", "JUNGLE"), ("jg", "JUNGLE"), ("jng", "JUNGLE"),
    ("rung", "JUNGLE"), ("di rung", "JUNGLE"), ("mid", "MIDDLE"), ("middle", "MIDDLE"), ("duong giua", "MIDDLE"),
    ("bot", "BOTTOM"), ("bottom", "BOTTOM"), ("adc", "BOTTOM"), ("ad", "BOTTOM"), ("xa thu", "BOTTOM"),
    ("duong duoi", "BOTTOM"), ("support", "UTILITY"), ("sup", "UTILITY"), ("utility", "UTILITY"), ("ho tro", "UTILITY"),
];

fn is_mn(c: char) -> bool {
    let u = c as u32;
    if u < 0x300 {
        return false;
    }
    MN_RANGES
        .binary_search_by(|&(a, b)| {
            if u < a {
                std::cmp::Ordering::Greater
            } else if u > b {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn fold_char(c: char) -> char {
    match FOLD_TABLE.binary_search_by(|&(k, _)| k.cmp(&c)) {
        Ok(i) => FOLD_TABLE[i].1,
        Err(_) => c,
    }
}

/// Python `fold(text)` (line 123): lowercase + NFD + drop Mn, `đ`/`ð` -> `d`.
/// Decomposition uses a table generated from Python `unicodedata` for Latin (U+00C0-024F,
/// U+1E00-1EFF: all Vietnamese letters); other scripts keep their accents (Python would strip).
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.to_lowercase().chars() {
        if c == 'đ' || c == 'ð' {
            out.push('d');
        } else if !is_mn(c) {
            out.push(fold_char(c));
        }
    }
    out
}

/// Python `compact(text)` (line 131): fold + drop everything but `[a-z0-9]`.
pub fn compact(text: &str) -> String {
    fold(text).chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect()
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("static regex"))
}

/// Python `clean(text)` (line 139).
pub fn clean(text: &str) -> String {
    static TAG: OnceLock<Regex> = OnceLock::new();
    static PH: OnceLock<Regex> = OnceLock::new();
    static WS: OnceLock<Regex> = OnceLock::new();
    let t = re(&TAG, r"<[^>]+>").replace_all(text, " ");
    let t = re(&PH, r"\{\{[^}]*\}\}|%i:[^%]*%|@[A-Za-z0-9_.]+@").replace_all(&t, "");
    re(&WS, r"\s+").replace_all(&t, " ").trim().to_string()
}

/// Python `tokens(text_folded)` (line 145): `[a-z0-9]+` runs.
pub fn tokens(text_folded: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text_folded.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

const STOP_WORDS: &str = "dich ke tuong cua co la va nhieu rat khi thi nao gi cho voi nhung mot cac de bi duoc
nay do den tu trong ra vao len xuong hay hoac ma nen can phai con se da dang the nhu sao ai minh ban
toi chung no han em anh chi lam khien
the a an of to and or is are in on for with when it its his her their by be as at that this from";

/// Python `STOP` (line 149).
pub fn is_stop(w: &str) -> bool {
    static S: OnceLock<HashSet<&'static str>> = OnceLock::new();
    S.get_or_init(|| STOP_WORDS.split_whitespace().collect()).contains(w)
}

/// Python `SYNONYMS` (line 155), same order (Python dict order matters for term order).
pub const SYNONYMS: &[(&str, &[&str])] = &[
    ("hoi mau", &["heal", "heals", "healing", "restore", "sustain"]),
    ("hut mau", &["lifesteal", "omnivamp", "drain"]),
    ("la chan", &["shield"]), ("khien", &["shield"]),
    ("luot", &["dash"]), ("nhay", &["leap", "jump", "blink"]), ("dich chuyen", &["teleport", "blink"]),
    ("choang", &["stun"]), ("trói", &["root"]), ("troi", &["root"]), ("troi chan", &["root"]),
    ("hat tung", &["knock", "airborne"]), ("ap che", &["suppress"]), ("lam cham", &["slow"]),
    ("cam lang", &["silence"]), ("khieu khich", &["taunt"]), ("hoang so", &["fear"]), ("me hoac", &["charm"]),
    ("tang hinh", &["invisible", "camouflage", "stealth"]), ("sat thuong chuan", &["true"]),
    ("vet thuong sau", &["grievous"]), ("giam hoi mau", &["grievous"]), ("khong che", &["stun", "root", "cc"]),
    ("danh xa", &["ranged", "range"]), ("can chien", &["melee"]), ("ca mau", &["poke"]), ("cau mau", &["poke"]),
    ("do don", &["tank"]), ("sat thu", &["assassin"]), ("dau si", &["fighter"]), ("phap su", &["mage"]),
    ("xa thu", &["marksman"]), ("ho tro", &["support"]), ("don tay", &["burst"]), ("don chi mang", &["critical"]),
    ("toc bien", &["mobility", "dash"]), ("chieu cuoi", &["ultimate"]), ("noi tai", &["passive"]),
];

/// Python `MECH` (line 173): key -> (english regex, folded-vietnamese regex, vi label). Same order.
pub const MECH: &[(&str, &str, &str, &str)] = &[
    ("heal", r"\bheal|restores? \d*\s*(health|hp)|regenerat|life ?steal|omnivamp|\bdrain",
     r"hoi (lai )?(\w+ )?mau|hoi phuc|hut mau", "hồi máu"),
    ("shield", r"\bshield", r"la chan|tao khien", "lá chắn"),
    ("dash", r"\bdash|\bleaps?\b|\blunges?\b|\bjumps?\b|\bvaults?\b|charges? (forward|toward)|\bblink|teleport",
     r"\bluot\b|\bnhay\b|dich chuyen|lao (toi|ve|den)", "lướt/nhảy"),
    ("hard_cc", r"\bstun|\broots?\b|\brooting|knock(s|ed|ing)? (up|back|aside)|airborne|suppress|\bcharm|\btaunt|\bfear|\bsleep|\bpull(s|ing)?\b",
     r"choang|troi chan|hat tung|ap che|me hoac|khieu khich|hoang so|ru ngu|day lui", "khống chế cứng"),
    ("slow", r"\bslow", r"lam cham", "làm chậm"),
    ("stealth", r"invisib|camouflag|stealth", r"tang hinh|nguy trang", "tàng hình"),
    ("true_damage", r"true damage", r"sat thuong chuan", "sát thương chuẩn"),
    ("pct_hp", r"(maximum|max|missing|current) health", r"mau toi da|mau da mat|luong mau hien tai", "sát thương theo % máu"),
    ("antiheal", r"grievous", r"vet thuong sau|giam (hieu qua )?hoi mau", "giảm hồi máu"),
    ("cc_immune", r"unstoppable|immune to (crowd control|cc|disables|slows)|cleanse|tenacity|untargetable",
     r"mien nhiem (hieu ung )?khong che|khong the can pha|khong the bi chon", "miễn khống chế/không thể chọn"),
    ("silence", r"\bsilenc", r"cam lang", "câm lặng"),
];

/// Compiled `_MECH_RE` (line 191): key -> (english, case-insensitive; folded vietnamese).
pub(crate) fn mech_res() -> &'static [(&'static str, Regex, Regex)] {
    static R: OnceLock<Vec<(&'static str, Regex, Regex)>> = OnceLock::new();
    R.get_or_init(|| {
        MECH.iter()
            .map(|(k, en, vi, _)| {
                (*k, Regex::new(&format!("(?i){en}")).expect("mech en"), Regex::new(vi).expect("mech vi"))
            })
            .collect()
    })
}

/// Python `MECH_VI` (line 192).
pub fn mech_vi(key: &str) -> Option<&'static str> {
    MECH.iter().find(|m| m.0 == key).map(|m| m.3)
}

/// Python `mechanics_of(text_en, text_vi_folded)` (line 195): mechanic keys found by `MECH`,
/// sorted (Python returns a set that every caller sorts).
pub fn mechanics_of(text_en: &str, text_vi_folded: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = mech_res()
        .iter()
        .filter(|(_, en, vi)| {
            (!text_en.is_empty() && en.is_match(text_en)) || (!text_vi_folded.is_empty() && vi.is_match(text_vi_folded))
        })
        .map(|(k, _, _)| *k)
        .collect();
    out.sort_unstable();
    out
}

/// Python `TAG_VI` (line 203).
pub fn tag_vi(tag: &str) -> &str {
    match tag {
        "Fighter" => "Đấu sĩ",
        "Tank" => "Đỡ đòn",
        "Mage" => "Pháp sư",
        "Assassin" => "Sát thủ",
        "Marksman" => "Xạ thủ",
        "Support" => "Hỗ trợ",
        _ => tag,
    }
}

/// Python `ROLE_VI` (line 205).
pub fn role_vi(role: &str) -> &str {
    match role {
        "TOP" => "Đường trên",
        "JUNGLE" => "Đi rừng",
        "MIDDLE" => "Đường giữa",
        "BOTTOM" => "Xạ thủ (bot)",
        "UTILITY" => "Hỗ trợ",
        _ => role,
    }
}

/// Python `_ROLE_TABLE` (line 210), verbatim.
pub const ROLE_TABLE_TEXT: &str = "
TOP: Aatrox Ambessa Camille Chogath Darius DrMundo Fiora Gangplank Garen Gnar Gragas Gwen Heimerdinger Illaoi Irelia Jax Jayce KSante Kayle Kennen Kled Malphite Mordekaiser Nasus Olaf Ornn Pantheon Poppy Quinn Renekton Riven Rumble Ryze Sett Shen Singed Sion Teemo Trundle Tryndamere Urgot Vayne Volibear MonkeyKing Yasuo Yone Yorick Akali Sylas Vladimir Cassiopeia Zac Warwick Aurora Skarner Udyr TahmKench
JUNGLE: Amumu Belveth Briar Diana Ekko Elise Evelynn Fiddlesticks Gragas Graves Hecarim Ivern JarvanIV Karthus Kayn Khazix Kindred LeeSin Lillia MasterYi Nidalee Nocturne Nunu Olaf Poppy Rammus RekSai Rengar Sejuani Shaco Shyvana Skarner Talon Trundle Udyr Vi Viego Volibear Warwick MonkeyKing XinZhao Zac Zed Naafiri Qiyana Jax Brand Zyra Taliyah Pantheon
MIDDLE: Ahri Akali Akshan Anivia Annie AurelionSol Aurora Azir Cassiopeia Corki Diana Ekko Fizz Galio Hwei Irelia Kassadin Katarina Leblanc Lissandra Lux Malzahar Mel Naafiri Neeko Orianna Qiyana Ryze Sylas Syndra Taliyah Talon TwistedFate Veigar Velkoz Vex Viktor Vladimir Xerath Yasuo Yone Zed Ziggs Zoe Smolder Tristana Swain Kennen Heimerdinger Lucian Pantheon Jayce Kayle Malphite
BOTTOM: Aphelios Ashe Caitlyn Draven Ezreal Jhin Jinx Kaisa Kalista KogMaw Lucian MissFortune Nilah Samira Senna Sivir Smolder Tristana Twitch Varus Vayne Xayah Zeri Yunara Ziggs Swain Seraphine Karthus Hwei Corki
UTILITY: Alistar Bard Blitzcrank Brand Braum Janna Karma Leona Lulu Lux Maokai Milio Morgana Nami Nautilus Neeko Pantheon Poppy Pyke Rakan Rell Renata Senna Seraphine Sona Soraka Swain TahmKench Taric Thresh Velkoz Xerath Yuumi Zilean Zyra Mel Hwei Elise Galio Camille Shaco Leblanc Ashe
";

/// Python `ROLE_TABLE` (line 217): Data Dragon id -> roles in table order.
pub fn role_table() -> &'static HashMap<String, Vec<String>> {
    static T: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    T.get_or_init(|| {
        let mut m: HashMap<String, Vec<String>> = HashMap::new();
        for line in ROLE_TABLE_TEXT.trim().lines() {
            let Some((r, names)) = line.split_once(':') else { continue };
            for n in names.split_whitespace() {
                let v = m.entry(n.to_string()).or_default();
                if !v.iter().any(|x| x == r) {
                    v.push(r.to_string());
                }
            }
        }
        m
    })
}

/// Python `EXTRA_ALIASES` (line 225): folded/compact alias -> Data Dragon id. Same order.
pub const EXTRA_ALIASES: &[(&str, &str)] = &[
    ("mf", "MissFortune"), ("tf", "TwistedFate"), ("j4", "JarvanIV"), ("jarvan", "JarvanIV"), ("asol", "AurelionSol"),
    ("kog", "KogMaw"), ("rek", "RekSai"), ("ww", "Warwick"), ("mundo", "DrMundo"), ("cass", "Cassiopeia"),
    ("kat", "Katarina"), ("ez", "Ezreal"), ("yi", "MasterYi"), ("khi", "MonkeyKing"), ("wu", "MonkeyKing"),
    ("monkey", "MonkeyKing"), ("monkeyking", "MonkeyKing"), ("nunu", "Nunu"), ("willump", "Nunu"), ("lee", "LeeSin"),
    ("kha", "Khazix"), ("k6", "Khazix"), ("cho", "Chogath"), ("vel", "Velkoz"), ("lb", "Leblanc"), ("gp", "Gangplank"),
    ("heimer", "Heimerdinger"), ("fiddle", "Fiddlesticks"), ("fid", "Fiddlesticks"), ("tk", "TahmKench"),
    ("tahm", "TahmKench"), ("xin", "XinZhao"), ("trynd", "Tryndamere"), ("noc", "Nocturne"), ("morde", "Mordekaiser"),
    ("voli", "Volibear"), ("blitz", "Blitzcrank"), ("naut", "Nautilus"), ("sej", "Sejuani"), ("ori", "Orianna"),
    ("seju", "Sejuani"), ("ksante", "KSante"), ("belveth", "Belveth"), ("kaisa", "Kaisa"), ("renata", "Renata"),
    ("aphe", "Aphelios"), ("cait", "Caitlyn"), ("vlad", "Vladimir"), ("malph", "Malphite"), ("hec", "Hecarim"),
    ("panth", "Pantheon"), ("eve", "Evelynn"), ("kass", "Kassadin"), ("trist", "Tristana"), ("yum", "Yuumi"),
];

/// Python `_as_role(s)` (line 532): role code from a code or a (folded) Vietnamese/English alias.
pub fn as_role(s: &str) -> Option<&'static str> {
    let u = s.trim().to_uppercase();
    if let Some(r) = ROLES.iter().find(|r| **r == u) {
        return Some(*r);
    }
    let f = fold(s);
    let f = f.trim();
    ROLE_ALIASES.iter().find(|(k, _)| *k == f).map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_matches_python() {
        assert_eq!(fold("Địch HỒI MÁU nhiều"), "dich hoi mau nhieu");
        assert_eq!(fold("Ngộ Không"), "ngo khong");
        assert_eq!(fold("Kha'Zix"), "kha'zix");
        assert_eq!(compact("Kha'Zix"), "khazix");
        assert_eq!(fold("Nộ Long Cước ð"), "no long cuoc d");
        assert_eq!(fold(""), "");
    }

    #[test]
    fn clean_and_tokens() {
        assert_eq!(clean("<b>Hit</b> {{ x }} for @Dmg@  dmg %i:scale% ok "), "Hit for dmg ok");
        assert_eq!(tokens("a-b c9 'x"), vec!["a", "b", "c9", "x"]);
    }

    #[test]
    fn mechanics() {
        let m = mechanics_of("Soraka heals an ally.", &fold("Tạo vùng câm lặng kẻ địch."));
        assert_eq!(m, vec!["heal", "silence"]);
        assert_eq!(as_role("rừng"), Some("JUNGLE"));
        assert_eq!(as_role(" top "), Some("TOP"));
        assert_eq!(as_role("xyz"), None);
    }
}
