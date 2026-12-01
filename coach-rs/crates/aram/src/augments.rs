//! Augment tags + the augment DB used for matching and scoring.
//! Python aram_mayhem.py: `RIOT_TAG_BITS` 209, `KEYWORDS` 213, `REQUIREMENTS` 247, `TAG_VI` 260,
//! `REQ_VI` 272, `RARITY_VI` 275, `TAG_SHORT_VI` 277, `short_tags_vi` 290, `tag_augment` 297,
//! `SAMPLE_AUGMENTS` 384, `sample_db` 410, `AugmentDB` 416-530.

use crate::store::{MayhemStore, Stat, ARAMKIT_CREDIT};
use crate::text::NameIndex;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// One augment (Python dict: id, key, name_en, name_vi, desc_en, desc_vi, rarity, ability, riot_tags,
/// display_tags, modes + computed tags/reqs). `tags`/`reqs` are never stored on disk.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Augment {
    #[serde(deserialize_with = "de_id")]
    pub id: String,
    pub key: String,
    pub name_en: String,
    pub name_vi: String,
    pub desc_en: String,
    pub desc_vi: String,
    /// 0 Bạc, 1 Vàng, 2 Kim Cương (`RARITY_VI`).
    pub rarity: i64,
    pub ability: bool,
    pub riot_tags: i64,
    pub display_tags: Vec<Value>,
    pub modes: Vec<String>,
    #[serde(skip)]
    pub tags: BTreeSet<String>,
    #[serde(skip)]
    pub reqs: BTreeSet<String>,
}

fn de_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::Deserialize;
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Null => String::new(),
        v => v.to_string(),
    })
}

/// Python `RIOT_TAG_BITS` (209): only bits whose meaning is clear.
pub const RIOT_TAG_BITS: &[(i64, &str)] =
    &[(16, "req_cc"), (32, "req_dash"), (64, "summoner"), (1024, "ult"), (2048, "healshield"), (4096, "ally")];

/// Python `KEYWORDS` (213): tag -> regexes on the English name + cleaned description (case-insensitive).
pub const KEYWORDS: &[(&str, &[&str])] = &[
    ("ap", &[r"ability power", r"\bAP\b", r"deathcap", r"zhonya", r"stormsurge", r"needlessly large rod"]),
    ("ad", &[r"attack damage", r"lethality", r"infinity edge", r"collector", r"hydra", r"sundered sky", r"sheen"]),
    ("adaptive", &[r"adaptive force"]),
    ("as", &[r"attack speed", r"lethal tempo"]),
    ("crit", &[r"critical strike", r"crit chance", r"critically strike", r"\bcrit\b"]),
    ("onhit", &[r"on-hit", r"on hit"]),
    ("auto", &[r"your attacks", r"basic attack", r"\battacks? (?:deal|fire|shoot|grant|apply|stack|bounce)", r"every (?:third|4th)"]),
    ("ability", &[r"your abilities", r"ability damage", r"abilities that damage", r"spell hits", r"casting an ability",
                  r"after casting", r"the chosen ability", r"damaging ability"]),
    ("ah", &[r"ability haste", r"cooldown reduction", r"refund", r"reduce the cooldown", r"resets? the cooldown"]),
    ("ult", &[r"ultimate"]),
    ("mana", &[r"\bmana\b"]),
    ("tank", &[r"max health", r"\bhealth\b", r"armor", r"magic resist", r"damage reduction", r"heartsteel", r"sunfire",
               r"hollow radiance", r"critically defend", r"aftershock", r"glacial"]),
    ("healshield", &[r"heal and shield power", r"heals? and shields?", r"healing and shielding", r"\bshield(?:s|ing)?\b", r"\bheal(?:s|ing|ed)?\b"]),
    ("heal_self", &[r"omnivamp", r"life ?steal", r"heals? you", r"restores? health", r"regenerat"]),
    ("ally", &[r"\ball(?:y|ies|ied)\b"]),
    ("cc", &[r"\bslow", r"stun", r"knock", r"immobiliz", r"fear", r"taunt", r"charm", r"polymorph", r"root"]),
    ("mobility", &[r"movement speed", r"move speed", r"\bghost\b", r"\bdash\b", r"slow resist"]),
    ("range", &[r"attack range"]),
    ("pen", &[r"penetration", r"lethality", r"shred"]),
    ("burn", &[r"\bburn", r"damage over time"]),
    ("true", &[r"true damage"]),
    ("economy", &[r"\bgold\b", r"stat anvil"]),
    ("stacking", &[r"permanently", r"infinitely stacking", r"\bstacks?\b", r"quest"]),
    ("snowball", &[r"takedown", r"on kill", r"executing"]),
    ("summoner", &[r"summoner spell", r"\bflash\b", r"snowball"]),
    ("pets", &[r"summons?\b"]),
    ("random", &[r"\brandom\b", r"transmute"]),
    ("poke", &[r"snipe", r"max range", r"max attack range", r"distance traveled"]),
    ("lessdmg", &[r"less damage", r"cannot use your ultimate", r"reduce max health"]),
];

/// Python `REQUIREMENTS` (247): requirement tag -> (champion trait, regexes).
pub const REQUIREMENTS: &[(&str, &str, &[&str])] = &[
    ("req_dash", "dash", &[r"dash, (?:leap, )?blink", r"after (?:using )?a dash", r"dash or blink", r"dash, blink, or teleport"]),
    ("req_cc", "cc", &[r"immobiliz(?:e|ing) or ground", r"when you immobilize", r"immobilizing an enemy"]),
    ("req_pets", "pets", &[r"your summons"]),
    ("req_spin", "spin", &[r"spin abilities"]),
    ("req_mana", "mana", &[r"your mana costs", r"of the mana you spend", r"mana from your items", r"half of your mana",
                           r"based on your max mana"]),
    ("req_ally", "ally_support", &[r"heal(?:ing|s)? (?:or|and) shield(?:ing)? (?:your |allied |an )?all", r"buffing, healing",
                                   r"shielding an ally", r"used on an ally"]),
    ("req_channel", "channel", &[r"channeling"]),
    ("req_stealth", "stealth", &[r"exiting stealth"]),
];

/// Champion trait a requirement tag needs (`REQUIREMENTS[r][0]`).
pub fn req_trait(req: &str) -> &'static str {
    REQUIREMENTS.iter().find(|(r, _, _)| *r == req).map(|(_, t, _)| *t).unwrap_or("")
}

/// Python `TAG_VI` (260). Order = Python dict order (used to seed `champ_weights`).
pub const TAG_VI: &[(&str, &str)] = &[
    ("ap", "tăng sức mạnh phép"), ("ad", "tăng sức mạnh công kích"), ("adaptive", "tăng sức mạnh thích ứng"),
    ("as", "tăng tốc đánh"), ("crit", "tăng chí mạng"), ("onhit", "cộng hưởng hiệu ứng đòn đánh"),
    ("auto", "dựa vào đòn đánh thường"), ("ability", "dựa vào kỹ năng"), ("ah", "giảm hồi chiêu"),
    ("ult", "dựa vào chiêu cuối"), ("mana", "liên quan năng lượng"), ("tank", "tăng chống chịu"),
    ("healshield", "tăng hồi máu và lá chắn"), ("heal_self", "hút máu, tự hồi máu"), ("ally", "buff đồng minh"),
    ("cc", "thêm khống chế"), ("mobility", "tăng cơ động"), ("range", "tăng tầm đánh"), ("pen", "xuyên kháng"),
    ("burn", "gây đốt theo thời gian"), ("true", "sát thương chuẩn"), ("economy", "thêm vàng hoặc chỉ số"),
    ("stacking", "cộng dồn về cuối trận"), ("snowball", "mạnh lên khi hạ gục"), ("summoner", "là phép bổ trợ"),
    ("pets", "tăng sức mạnh linh thú"), ("random", "ngẫu nhiên"), ("poke", "cấu rỉa tầm xa"),
    ("lessdmg", "đổi lấy giảm sát thương"),
];

pub fn tag_vi(t: &str) -> String {
    TAG_VI.iter().find(|(k, _)| *k == t).map(|(_, v)| v.to_string()).unwrap_or_else(|| t.to_string())
}

/// Python `REQ_VI` (272).
pub const REQ_VI: &[(&str, &str)] = &[
    ("dash", "kỹ năng lướt"), ("cc", "kỹ năng khống chế"), ("pets", "linh thú"), ("spin", "kỹ năng xoay"),
    ("mana", "năng lượng mana"), ("ally_support", "kỹ năng hồi máu hoặc khiên cho đồng minh"),
    ("channel", "kỹ năng vận sức"), ("stealth", "tàng hình"),
];

pub fn req_vi(t: &str) -> String {
    REQ_VI.iter().find(|(k, _)| *k == t).map(|(_, v)| v.to_string()).unwrap_or_else(|| t.to_string())
}

/// Python `RARITY_VI` (275).
pub fn rarity_vi(r: i64) -> &'static str {
    match r {
        0 => "Bạc",
        1 => "Vàng",
        2 => "Kim Cương",
        _ => "?",
    }
}

/// Python `TAG_SHORT_VI` (277) in `TAG_SHORT_ORDER` (285) order.
pub const TAG_SHORT: &[(&str, &str)] = &[
    ("tank", "chống chịu"), ("ap", "phép"), ("ad", "công"), ("crit", "chí mạng"), ("onhit", "on-hit"),
    ("as", "tốc đánh"), ("healshield", "hồi/khiên"), ("ally", "buff đồng đội"), ("heal_self", "hút máu"),
    ("ah", "hồi chiêu"), ("ult", "chiêu cuối"), ("pen", "xuyên kháng"), ("burn", "đốt"), ("true", "chuẩn"),
    ("cc", "khống chế"), ("mobility", "cơ động"), ("poke", "cấu rỉa"), ("pets", "linh thú"), ("stacking", "cộng dồn"),
    ("snowball", "hạ gục"), ("economy", "vàng"), ("summoner", "phép bổ trợ"), ("adaptive", "thích ứng"),
    ("ability", "kỹ năng"), ("auto", "đánh thường"), ("range", "tầm đánh"), ("mana", "năng lượng"),
    ("random", "ngẫu nhiên"), ("lessdmg", "giảm sát thương"),
];

/// Python `short_tags_vi(aug, n=3)` (290).
pub fn short_tags_vi(aug: &Augment, n: usize) -> String {
    TAG_SHORT.iter().filter(|(t, _)| aug.tags.contains(*t)).take(n).map(|(_, v)| *v).collect::<Vec<_>>().join(", ")
}

struct Compiled {
    keywords: Vec<(&'static str, Vec<Regex>)>,
    reqs: Vec<(&'static str, Vec<Regex>)>,
    ap_to_ad: Regex,
    ad_to_ap: Regex,
    heal_power: Regex,
}

fn ci(p: &str) -> Regex {
    Regex::new(&format!("(?i){p}")).expect("static regex")
}

fn compiled() -> &'static Compiled {
    static C: OnceLock<Compiled> = OnceLock::new();
    C.get_or_init(|| Compiled {
        keywords: KEYWORDS.iter().map(|(t, ps)| (*t, ps.iter().map(|p| ci(p)).collect())).collect(),
        reqs: REQUIREMENTS.iter().map(|(r, _, ps)| (*r, ps.iter().map(|p| ci(p)).collect())).collect(),
        ap_to_ad: ci(r"convert ability power to"),
        ad_to_ap: ci(r"convert bonus attack damage to ability power"),
        heal_power: ci(r"heal and shield power|heals? and shields?"),
    })
}

/// Python `tag_augment(name_en, desc_en, riot_mask, ability_aug)` (297) -> (tags, requirement tags).
pub fn tag_augment(name_en: &str, desc_en: &str, riot_mask: i64, ability_aug: bool) -> (BTreeSet<String>, BTreeSet<String>) {
    let c = compiled();
    let text = format!("{name_en}. {desc_en}");
    let mut tags: BTreeSet<String> =
        c.keywords.iter().filter(|(_, rs)| rs.iter().any(|r| r.is_match(&text))).map(|(t, _)| t.to_string()).collect();
    let mut reqs: BTreeSet<String> =
        c.reqs.iter().filter(|(_, rs)| rs.iter().any(|r| r.is_match(&text))).map(|(t, _)| t.to_string()).collect();
    for (bit, t) in RIOT_TAG_BITS {
        if riot_mask & bit != 0 {
            if t.starts_with("req_") {
                reqs.insert(t.to_string());
            } else {
                tags.insert(t.to_string());
            }
        }
    }
    if ability_aug {
        tags.insert("ability".into());
    }
    if tags.contains("ap") && c.ap_to_ad.is_match(&text) {
        tags.remove("ap");
    }
    if tags.contains("ad") && c.ad_to_ap.is_match(&text) {
        tags.remove("ad");
    }
    if reqs.contains("req_ally") {
        tags.insert("ally".into());
    }
    if tags.contains("heal_self") && tags.contains("healshield") && !c.heal_power.is_match(&text) {
        tags.remove("healshield");
    }
    (tags, reqs)
}

/// Python `SAMPLE_AUGMENTS` (384): (en, vi, desc, rarity).
pub const SAMPLE_AUGMENTS: &[(&str, &str, &str, i64)] = &[
    ("Witchful Thinking", "Ngập Tràn Phép Thuật", "Gain X Ability Power.", 0),
    ("Blunt Force", "Đòn Đánh Vũ Bão", "Gain X% Attack Damage.", 0),
    ("Deft", "Khéo Léo", "Gain X% Attack Speed.", 0),
    ("Leg Day", "Ngày Tập Chân", "Gain X Movement Speed and X% Slow Resist.", 0),
    ("Light 'Em Up!", "Chiếu Sáng", "Every 4th Attack shoots 4 missiles dealing magic damage On-Hit.", 0),
    ("Mind to Matter", "Tâm Thành Vật", "Increase max Health by half of your Mana.", 0),
    ("Goredrink", "Uống Máu", "Gain X% Omnivamp.", 0),
    ("Typhoon", "Bão Tố", "Your Attacks shoot a missile at an additional target, dealing reduced damage and applying On-Hit effects.", 0),
    ("Big Brain", "Não To", "Gain X Shield for every X Ability Power. Resets on death or 70 seconds after depletion.", 1),
    ("It's Critical", "Chí Mạng Thôi", "Gain X% Crit chance.", 1),
    ("Recursion", "Đệ Quy", "Gain X Ability Haste.", 1),
    ("Firebrand", "Hỏa Ấn", "Your Attacks apply an infinitely stacking Burn On-Hit, dealing damage over time.", 1),
    ("Outlaw's Grit", "Bản Lĩnh Kẻ Ngoài Vòng", "After using a Dash, Blink, or Teleport Ability you gain X Armor and Magic Resist up to X stacks.", 1),
    ("Celestial Body", "Thân Thể Thiên Thể", "Gain X Health, but you deal X% less damage.", 1),
    ("Eureka", "Eureka", "Gain Ability Haste equal to X% Ability Power.", 2),
    ("Jeweled Gauntlet", "Găng Tay Nạm Ngọc", "Your Abilities can Critically Strike. Gain X Crit Chance.", 2),
    ("Dual Wield", "Song Kiếm", "Attacks fire a bolt that applies On-Hit effects at reduced strength. Gain X% total Attack Speed.", 2),
    ("Protein Shake", "Sữa Đạm", "Gain X% Heal and Shield Power based on bonus Armor and Magic Resist.", 2),
    ("Dashing", "Lướt Lướt", "Your dash, leap, blink, or teleport Abilities gain X Ability Haste.", 2),
    ("Courage of the Colossus", "Can Đảm Của Người Khổng Lồ", "Gain X Shield after Immobilizing or Grounding an enemy champion.", 2),
    ("Sonic Boom", "Bùng Nổ Âm Thanh", "Buffing, Healing, or Shielding your ally deals damage and Slows enemies surrounding them.", 0),
    ("First-Aid Kit", "Hộp Sơ Cứu", "Gain X% Heal and Shield Power.", 0),
];

/// Raw DB document (Python dict `{"source", "patch", "augments": [...]}`).
#[derive(Debug, Clone, Default)]
pub struct RawDb {
    pub source: String,
    pub patch: String,
    pub augments: Vec<Augment>,
}

/// Python `sample_db()` (410).
pub fn sample_db() -> RawDb {
    let augments = SAMPLE_AUGMENTS
        .iter()
        .map(|(en, vi, d, r)| Augment {
            id: en.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect(),
            name_en: en.to_string(),
            name_vi: vi.to_string(),
            desc_en: d.to_string(),
            rarity: *r,
            modes: vec!["KIWI".into()],
            ..Default::default()
        })
        .collect();
    RawDb { source: "built-in sample (no cache)".into(), patch: "sample".into(), augments }
}

fn raw_from_value(v: &Value) -> Option<RawDb> {
    let augs = v.get("augments")?.as_array()?;
    if augs.is_empty() {
        return None;
    }
    Some(RawDb {
        source: v.get("source").and_then(Value::as_str).unwrap_or("?").to_string(),
        patch: match v.get("patch") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => "?".into(),
            Some(o) => o.to_string(),
        },
        augments: augs.iter().filter_map(|a| serde_json::from_value(a.clone()).ok()).collect(),
    })
}

/// Python `class AugmentDB` (416).
#[derive(Clone, Default)]
pub struct AugmentDb {
    pub source: String,
    pub patch: String,
    pub store: Option<Arc<MayhemStore>>,
    pub generation: u64,
    pub augs: Vec<Augment>,
    by_id: HashMap<String, usize>,
    names: NameIndex<usize>,
    /// Drop-in `tierlist.json` entries by augment id.
    pub tiers: HashMap<String, Value>,
    pub tier_source: String,
}

impl std::fmt::Debug for AugmentDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AugmentDb").field("source", &self.source).field("patch", &self.patch).field("augs", &self.augs.len()).finish()
    }
}

impl AugmentDb {
    /// Python `AugmentDB(db, tiers, store)`.
    pub fn new(db: RawDb, tiers: Option<&Value>, store: Option<Arc<MayhemStore>>) -> AugmentDb {
        let generation = store.as_ref().map(|s| s.generation()).unwrap_or(0);
        let mut augs = Vec::new();
        let mut by_id = HashMap::new();
        let mut names = Vec::new();
        for mut a in db.augments {
            let (tags, reqs) = tag_augment(&a.name_en, &a.desc_en, a.riot_tags, a.ability);
            a.tags = tags;
            a.reqs = reqs;
            let i = augs.len();
            for (lang, n) in [("en", &a.name_en), ("vi", &a.name_vi)] {
                if !n.is_empty() {
                    names.push((n.clone(), i, lang.to_string()));
                }
            }
            if !(!a.id.is_empty() && a.id.chars().all(|c| c.is_ascii_digit())) {
                names.push((a.id.clone(), i, "en".to_string()));
            }
            by_id.insert(a.id.clone(), i);
            augs.push(a);
        }
        let mut db = AugmentDb {
            source: db.source,
            patch: db.patch,
            store,
            generation,
            augs,
            by_id,
            names: NameIndex::new(names),
            tiers: HashMap::new(),
            tier_source: String::new(),
        };
        if let Some(t) = tiers.filter(|t| t.is_object()) {
            db.tier_source = match t.get("source") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => crate::TIER_NAME.to_string(),
            };
            if let Some(map) = t.get("augments").and_then(Value::as_object) {
                for (key, val) in map {
                    let idx = db.by_id.get(key).copied().or_else(|| {
                        let (i, s, _, _) = db.names.lookup(key);
                        if s >= 0.9 { i } else { None }
                    });
                    if let (Some(i), true) = (idx, val.is_object()) {
                        let id = db.augs[i].id.clone();
                        db.tiers.insert(id, val.clone());
                    }
                }
            }
        }
        db
    }

    /// Python `sample_db()` wrapped in an `AugmentDB` (offline fixture used by tests and the demo).
    pub fn sample() -> AugmentDb {
        AugmentDb::new(sample_db(), None, None)
    }

    /// Python `AugmentDB.load(base, store)` (447): store (CommunityDragon + ARAMKit cache) first, then
    /// the legacy `augments.json`, then the sample; `tierlist.json` drop-in applied on top.
    pub fn load(base: &Path, store: Arc<MayhemStore>) -> AugmentDb {
        let legacy = crate::read_json(&base.join(crate::AUG_DB_NAME)).and_then(|v| raw_from_value(&v));
        let snap = store.augments();
        let db = if !snap.is_empty() {
            let old: HashMap<String, &Augment> =
                legacy.as_ref().map(|l| l.augments.iter().map(|a| (a.id.clone(), a)).collect()).unwrap_or_default();
            let augs = snap
                .iter()
                .map(|a| {
                    let mut a = a.clone();
                    if let Some(la) = old.get(&a.key) {
                        if a.desc_en.is_empty() {
                            a.desc_en = la.desc_en.clone();
                        }
                        a.desc_vi = la.desc_vi.clone();
                        a.riot_tags = la.riot_tags;
                        a.ability = la.ability;
                    }
                    a
                })
                .collect();
            let src = format!(
                "CommunityDragon cherry-augments (vi/en) + {}",
                if store.has_stats() { format!("số liệu {ARAMKIT_CREDIT}") } else { "chưa có số liệu".to_string() }
            );
            RawDb { source: src, patch: store.patch(), augments: augs }
        } else {
            legacy.unwrap_or_else(sample_db)
        };
        let tiers = crate::read_json(&base.join(crate::TIER_NAME));
        AugmentDb::new(db, tiers.as_ref().filter(|t| t.is_object()), Some(store))
    }

    pub fn by_id(&self, id: &str) -> Option<&Augment> {
        self.by_id.get(id).map(|&i| &self.augs[i])
    }

    /// Python `match(text)` (476) -> (augment, score 0..1, language "en"|"vi").
    pub fn match_title(&self, text: &str) -> (Option<&Augment>, f64, String) {
        let (i, s, lang, _) = self.names.lookup(text);
        (i.map(|i| &self.augs[i]), s, lang)
    }

    /// Python `has_data()` (487): scores include real numbers (drop-in tierlist or ARAMKit cache).
    pub fn has_data(&self) -> bool {
        !self.tiers.is_empty() || self.store.as_ref().is_some_and(|s| s.has_stats())
    }

    /// Python `data_source()` (491).
    pub fn data_source(&self) -> String {
        if !self.tiers.is_empty() {
            return format!("{} ({})", crate::TIER_NAME, self.tier_source);
        }
        if let Some(s) = self.store.as_ref().filter(|s| s.has_stats()) {
            let m = s.meta();
            let g = |k: &str| match m.get(k) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => "None".into(),
                Some(v) => v.to_string(),
            };
            return format!("{ARAMKIT_CREDIT}, bản {}, dữ liệu {}, {} trận", g("ak_version"), g("ak_dataDate"), g("ak_matches"));
        }
        String::new()
    }

    /// Python `real_tier(aug, champ)` (499) -> (tier, stats, per_champion).
    pub fn real_tier(&self, aug: &Augment, champ: &str) -> (String, Option<Stat>, bool) {
        let Some(store) = &self.store else { return (String::new(), None, false) };
        if !champ.is_empty() {
            if let Some(per) = store.champion_augments(champ, true) {
                if let Some(rec) = per.get(&aug.id).filter(|r| !r.tier.is_empty()) {
                    return (rec.tier.clone(), Some(rec.clone()), true);
                }
            }
        }
        if let Some(rec) = store.aug_global(&aug.id).filter(|r| !r.tier.is_empty()) {
            return (rec.tier.clone(), Some(rec), false);
        }
        (String::new(), None, false)
    }

    /// Python `tier_bonus(aug, champ)` (512) -> (bonus, reason).
    pub fn tier_bonus(&self, aug: &Augment, champ: &str) -> (f64, String) {
        let Some(t) = self.tiers.get(&aug.id) else {
            let (tier, rec, per) = self.real_tier(aug, champ);
            let Some(rec) = rec.filter(|_| !tier.is_empty()) else { return (0.0, String::new()) };
            let bonus = crate::score::tier_bonus_value(&tier) * if per { 1.0 } else { 0.5 };
            let scope = if per { "trên tướng này" } else { "chung" };
            return (bonus, format!("bậc {tier} {scope}, thắng {:.1}%", rec.wr * 100.0));
        };
        let mut bonus = 0.0;
        let mut why: Vec<String> = Vec::new();
        let tier: String = match t.get("tier") {
            Some(Value::String(s)) => s.to_uppercase().chars().take(1).collect(),
            Some(Value::Null) | None => String::new(),
            Some(v) => v.to_string().to_uppercase().chars().take(1).collect(),
        };
        let add = match tier.as_str() {
            "S" => Some(2.0),
            "A" => Some(1.0),
            "B" => Some(0.0),
            "C" => Some(-1.0),
            "D" => Some(-2.0),
            _ => None,
        };
        if let Some(v) = add {
            bonus += v;
            why.push(format!("hạng {tier}"));
        }
        let wr = t.get("champions").and_then(|c| c.get(champ)).cloned().or_else(|| t.get("winrate").cloned());
        if let Some(wr) = wr.and_then(|w| if w.is_boolean() { None } else { w.as_f64() }) {
            if 0.0 < wr && wr < 1.0 {
                bonus += ((wr - 0.5) * 40.0).clamp(-2.0, 2.0);
                why.push(format!("tỉ lệ thắng {:.1}%", wr * 100.0));
            }
        }
        (bonus, if why.is_empty() { String::new() } else { format!("dữ liệu ngoài: {}", why.join(", ")) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_from_text() {
        let (t, r) = tag_augment("Outlaw's Grit", "After using a Dash, Blink, or Teleport Ability you gain X Armor and Magic Resist up to X stacks.", 0, false);
        assert!(r.contains("req_dash") && t.contains("tank") && t.contains("stacking"), "{t:?} {r:?}");
        let (t, _) = tag_augment("Goredrink", "Gain X% Omnivamp.", 0, false);
        assert!(t.contains("heal_self") && !t.contains("healshield"));
        let (t, _) = tag_augment("X", "", 1024 | 16, false);
        assert!(t.contains("ult"));
    }

    #[test]
    fn sample_ids() {
        let db = AugmentDb::sample();
        assert!(db.by_id("LightEmUp").is_some() && db.by_id("ItsCritical").is_some());
    }
}
