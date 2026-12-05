//! Vietnamese tip text tables (pure data), ported verbatim from lol_coach.py. Text must be byte-for-
//! byte identical (golden tests compare spoken lines exactly). The string tables below were
//! generated from the Python source with `ast.literal_eval`, not retyped.
//!
//! - `MACRO_LESSONS` (line 45), `JUNGLE_MACRO_LESSONS` (56)
//! - `JUNGLE_META` (119: 41 champions), `JG_STYLE_TIPS` (162), `JG_CLEAR_TIPS` (169)
//! - `DEATH_ADVICE` (180)
//! - `CHAMP_SELF_TIPS` (256), `CHAMP_ENEMY_TIPS` (273), `JUNGLE_SELF_TIPS` (293)
//! - support: `SUP_CLASS` (310), `SUP_PLAN` (319), `SUP_PLAN_DEFAULT` (325), `SUP_VS` (326),
//!   `SUP_FIGHT` (356), `SUP_FIGHT_DEFAULT` (362), `SUP_ULT_TIPS` (363)
//!
//! Python dicts become `&[(key, value)]` slices in the Python insertion order (iteration order
//! matters for `_champ_tip`, which returns the first loose match). Exact-key lookups use
//! [`crate::consts::lookup`].

/// Python `_norm(name)` (line 462): keep only alphanumeric characters ("Kha'Zix" -> "KhaZix",
/// "Lee Sin" -> "LeeSin"). Python `str.isalnum` and Rust `char::is_alphanumeric` agree on every
/// champion name (Latin letters, digits, apostrophes, spaces, dots).
pub fn norm(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// `_norm(name).lower()`: the loose key used by `_champ_tip`, `_jg_meta`, `_sup_class`.
pub fn norm_key(name: &str) -> String {
    norm(name).to_lowercase()
}

/// Python `_champ_tip(table, name)` (line 466): first entry whose `_norm(key).lower()` equals
/// `_norm(name).lower()`; an empty key (name with no letters) -> `None`.
pub fn champ_tip(table: &[(&'static str, &'static str)], name: &str) -> Option<&'static str> {
    let key = norm_key(name);
    if key.is_empty() {
        return None;
    }
    table.iter().find(|(k, _)| norm_key(k) == key).map(|(_, v)| *v)
}

/// One `JUNGLE_META` row (Python tuple: gank style, plan, start camp, takes first scuttle,
/// first-gank lane top/mid/bot/end, clear speed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JgMeta {
    /// "fighter" | "assassin" | "mage" | "tank" (keys of `JG_STYLE_TIPS`).
    pub style: &'static str,
    /// "full" | "3camp" (first key of `ROUTE_ORDERS`).
    pub plan: &'static str,
    /// start camp: "red" | "blue" | "krugs" | "gromp".
    pub start: &'static str,
    pub scuttle: bool,
    /// "top" | "mid" | "bot" | "end" (= lane on the side the clear ends).
    pub gank: &'static str,
    /// "fast" | "medium" | "slow" (keys of `CLEAR_SEC`).
    pub speed: &'static str,
}

/// Python `_jg_meta(champ)` (line 509): loose-name lookup in [`JUNGLE_META`].
pub fn jg_meta(champ: &str) -> Option<JgMeta> {
    let key = norm_key(champ);
    if key.is_empty() {
        return None;
    }
    JUNGLE_META.iter().find(|(k, _)| norm_key(k) == key).map(|(_, m)| *m)
}

/// Python `JUNGLE_META` (line 119). ponytail: META HEURISTICS (patch 16.21), edit freely.
pub const JUNGLE_META: &[(&str, JgMeta)] = &[
    ("LeeSin", JgMeta { style: "fighter", plan: "3camp", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Graves", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Kayn", JgMeta { style: "assassin", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "medium" }),
    ("Elise", JgMeta { style: "mage", plan: "3camp", start: "red", scuttle: false, gank: "end", speed: "medium" }),
    ("Viego", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Khazix", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Nidalee", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Amumu", JgMeta { style: "tank", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "medium" }),
    ("Warwick", JgMeta { style: "fighter", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "medium" }),
    ("MasterYi", JgMeta { style: "fighter", plan: "full", start: "krugs", scuttle: false, gank: "end", speed: "fast" }),
    ("Sejuani", JgMeta { style: "tank", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Lillia", JgMeta { style: "mage", plan: "full", start: "gromp", scuttle: true, gank: "end", speed: "fast" }),
    ("Ivern", JgMeta { style: "mage", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "fast" }),
    ("Rammus", JgMeta { style: "tank", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Nocturne", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Shaco", JgMeta { style: "assassin", plan: "3camp", start: "red", scuttle: false, gank: "end", speed: "medium" }),
    ("RekSai", JgMeta { style: "fighter", plan: "3camp", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("JarvanIV", JgMeta { style: "fighter", plan: "3camp", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Vi", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("XinZhao", JgMeta { style: "fighter", plan: "3camp", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Diana", JgMeta { style: "fighter", plan: "full", start: "blue", scuttle: true, gank: "mid", speed: "fast" }),
    ("Fiddlesticks", JgMeta { style: "mage", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "medium" }),
    ("Hecarim", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Briar", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Belveth", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Zac", JgMeta { style: "tank", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "medium" }),
    ("Maokai", JgMeta { style: "tank", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "slow" }),
    ("Ekko", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "mid", speed: "medium" }),
    ("Kindred", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Volibear", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Udyr", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Skarner", JgMeta { style: "tank", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Evelynn", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "mid", speed: "medium" }),
    ("Karthus", JgMeta { style: "mage", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "fast" }),
    ("Rengar", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "end", speed: "medium" }),
    ("Taliyah", JgMeta { style: "mage", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "fast" }),
    ("Talon", JgMeta { style: "assassin", plan: "full", start: "red", scuttle: true, gank: "mid", speed: "fast" }),
    ("Nunu", JgMeta { style: "tank", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "medium" }),
    ("Shyvana", JgMeta { style: "fighter", plan: "full", start: "red", scuttle: true, gank: "end", speed: "fast" }),
    ("Zyra", JgMeta { style: "mage", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "fast" }),
    ("Brand", JgMeta { style: "mage", plan: "full", start: "blue", scuttle: true, gank: "end", speed: "fast" }),
];

/// Python `JG_CLEAR_TIPS` (line 169): one-shot clearing lessons (game time, line). The f-string
/// values are inlined: `SMALL_CAMP_RESPAWN` 135, `BUFF_RESPAWN // 60` 5, `SCUTTLE_RESPAWN` 150,
/// `FULL_CLEAR_GOLD` 529 (a unit test re-derives them from `consts`).
pub const JG_CLEAR_TIPS: &[(f64, &str)] = &[
    (270.0, "Giờ hồi bãi: bãi nhỏ 135 giây, bùa 5 phút, Cua 150 giây sau khi bị ăn. Nhớ giờ dọn để quay lại đúng lúc."),
    (330.0, "Dọn bãi: dùng chiêu diện rộng trúng cả bãi, đánh thường xen giữa các chiêu, kéo quái nhỏ về một chỗ."),
    (390.0, "Bùa Đỏ làm chậm và thiêu đốt, gank khi đang có Đỏ. Bùa Xanh hồi năng lượng và giảm hồi chiêu, giữ để dọn nhanh."),
    (450.0, "Đi gank thì dọn bãi nằm trên đường đi trước. Đừng bỏ bãi dở dang, quái hồi đầy máu là mất thời gian."),
    (570.0, "Cua cho tầm nhìn sông và tốc chạy: lấy Cua phía mục tiêu sắp ra, hoặc phía ngược với rừng địch vừa lộ."),
    (690.0, "Tránh đi bộ thừa: một vòng 6 bãi cho khoảng 529 tiền, rời rừng phải có lý do là gank, mục tiêu hoặc về nhà."),
];

/// Python `SUP_CLASS` (line 310) source table: class -> space-separated champion names. Python
/// builds `{name.lower(): class}`; use [`sup_class_of`].
pub const SUP_CLASS_NAMES: &[(&str, &str)] = &[
    ("enchanter", "Lulu Janna Soraka Nami Sona Yuumi Karma Seraphine Milio Renata"),
    ("engage", "Leona Alistar Braum Rell Taric Rakan"),
    ("pick", "Blitzcrank Thresh Pyke Nautilus Bard"),
    ("poke", "Lux Zyra Brand Xerath Velkoz Zilean Morgana"),
];

/// Python `SUP_CLASS.get(key)` where `key` is already lowercased (`_sup_class` passes
/// `_norm(champ).lower()`). Later classes win on a duplicate name, as in the Python dict build.
pub fn sup_class_of(key_lower: &str) -> Option<&'static str> {
    SUP_CLASS_NAMES
        .iter()
        .rev()
        .find(|(_, names)| names.split_whitespace().any(|n| n.to_lowercase() == key_lower))
        .map(|(cls, _)| *cls)
}

/// Python `SUP_PLAN_DEFAULT` (line 325).
pub const SUP_PLAN_DEFAULT: &str = "kiểu linh hoạt: cấp 1 nên cân nhắc đi theo nhịp của ADC, giữ chiêu cho lúc địch vào. Có thể giữ lính gần trụ nhà cho an toàn";
/// Python `SUP_FIGHT_DEFAULT` (line 362).
pub const SUP_FIGHT_DEFAULT: &str = "nên cân nhắc đứng gần ADC và giữ chiêu cuối cho chủ lực";

/// Python `MACRO_LESSONS` (lol_coach.py).
pub const MACRO_LESSONS: &[&str] = &[
    "Quản lý lính: yếu thì giữ lính gần trụ, mạnh thì đẩy nhanh để lấy tempo.",
    "Tempo: đẩy xong lính trước đối thủ thì được quyền đi trước.",
    "Đổi mục tiêu: không giữ được Rồng thì đẩy trụ hoặc ăn Sứ Giả, đừng mất cả hai.",
    "Tầm nhìn: cắm mắt trước mục tiêu 45 giây, không cắm khi địch đã tới.",
    "Biến về: đẩy lính vào trụ địch rồi về, để lính chết dưới trụ và không mất CS.",
    "Power spike: mốc tướng mạnh lên là lên 6, hoàn thành món đồ, hoặc đủ cấp.",
    "Lane priority: đẩy lính trước thì đi trước, không có thì ôm trụ farm.",
    "Hơn người thì ép mục tiêu, thiếu người thì lùi về farm an toàn.",
    "Giữ lính (freeze): địch đẩy sang thì đứng chắn lính ngoài tầm trụ mình, giữ vị trí farm an toàn.",
    "Đẩy chậm (slow push): đánh lính chậm để dồn một đợt lớn rồi đẩy ập vào trụ khi có rừng hoặc mục tiêu.",
    "Crash rồi về: đợt lính đẩy vào trụ địch thì về ngay, địch mất lính còn mình mua đồ không mất CS.",
    "Giáp trụ: đẩy lính vào trụ khi địch vắng hoặc vừa chết để ăn lớp giáp, hết lính thì lùi.",
    "Rồng linh hồn: đội chạm 4 rồng trước mạnh hẳn, nên từ rồng thứ 3 phải có mặt trước 45 giây.",
    "Baron: đẩy lính hai đường trước rồi mới vào hang; địch ra trước thì câu, thiếu người thì bỏ.",
    "Sức ép đường biên: địch dồn một phía thì đẩy đường còn lại, xong rút trước khi họ quay lại.",
    "Dọn mắt địch: mang Máy Quét quanh mục tiêu trước khi vào, đừng để họ thấy đội hình.",
    "Đường thua: nhường bãi và lính xa, giữ lính sát trụ, dồn sức cho đường đang thắng.",
];

/// Python `JUNGLE_MACRO_LESSONS` (lol_coach.py).
pub const JUNGLE_MACRO_LESSONS: &[&str] = &[
    "Đi rừng: gank đường đang thắng để lăn cầu tuyết, đừng cứu mãi đường đã thua quá xa.",
    "Đi rừng: thấy rừng địch ở một phía thì sang phía còn lại ăn mục tiêu hoặc cướp bãi.",
    "Đi rừng: mỗi lần gank hỏng là mất một bãi, chỉ gank khi lính đẩy về phía đồng đội.",
    "Đi rừng: có mặt ở hang mục tiêu trước 60 giây, dọn bãi phía đó và cắm mắt trước.",
    "Đi rừng: biến về khi đã dọn xong một vòng, ra lại đúng lúc bãi hồi sinh.",
    "Đi rừng: giữ một lượt Trừng Phạt khi gần Rồng, Sứ Giả hoặc Baron.",
    "Đi rừng: gank theo đợt lính, đợi lính đẩy về phía đồng đội rồi vào, đừng gank khi lính đang đẩy ra.",
    "Đi rừng: đường đã thua quá xa thì bỏ, dồn gank đường đang thắng và giữ mục tiêu.",
    "Đi rừng: ăn xong mục tiêu thì đẩy trụ đường gần nhất rồi mới về dọn rừng.",
    "Đi rừng: trước Baron 60 giây dọn bãi phía trên, cắm mắt hang và đẩy lính đường giữa trước.",
    "Đi rừng: từ rồng thứ 3 giữ Trừng Phạt và có mặt trước 60 giây, rồng linh hồn đổi cả trận.",
    "Đi rừng: hơn người sau giao tranh thì ăn Baron hoặc Rồng ngay, đừng về farm.",
    "Đi rừng: trước mục tiêu mang Máy Quét dọn mắt địch ở hang và đường vào.",
];

/// Python `JG_STYLE_TIPS` (lol_coach.py).
pub const JG_STYLE_TIPS: &[(&str, &str)] = &[
    ("assassin", "Kiểu gank sát thủ: vào từ sau lưng hoặc bên hông, nhắm chủ lực mỏng ở đường giữa và đường dưới, tránh gank tướng đỡ đòn."),
    ("tank", "Kiểu gank đỡ đòn: vào trước mở bằng khống chế để đồng đội dồn sát thương, ưu tiên đường có sát thương mạnh."),
    ("mage", "Kiểu gank pháp sư: đặt khống chế hoặc cấu máu từ xa trước, đừng lao vào đầu, ưu tiên đường có khống chế nối được."),
    ("fighter", "Kiểu gank đấu sĩ: đánh tay đôi được, ép Tốc Biến rồi bám đuổi, gank được cả đường trên."),
];

/// Python `DEATH_ADVICE` (lol_coach.py).
pub const DEATH_ADVICE: &[(&str, &str)] = &[
    ("bị bắt khi thiếu người", "Thiếu người thì lùi, đừng đứng gần đối thủ khi không thấy ai trên bản đồ."),
    ("bị rừng địch bắt lẻ", "Cắm mắt lối vào rừng nhà, dọn bãi gần đồng đội khi rừng địch mất dấu."),
    ("bị gank hoặc phản gank, thiếu tầm nhìn", "Trước khi gank, xem rừng địch lần cuối ở đâu và cắm mắt bụi gần lane."),
    ("lặn trụ hỏng", "Chỉ lặn trụ khi có lính trong trụ và đồng đội đỡ đòn trụ trước."),
    ("thua đổi chiêu tay đôi", "Đánh tay đôi khi hơn cấp hoặc hơn đồ, không thì kéo về gần đồng đội."),
    ("bị bắt cả đôi cùng ADC", "Khi địch vào đủ người thì lùi cùng ADC về phía trụ, đừng đứng ngang hàng với ADC."),
];

/// Python `CHAMP_SELF_TIPS` (lol_coach.py).
pub const CHAMP_SELF_TIPS: &[(&str, &str)] = &[
    ("Ahri", "Đánh Ahri: giữ E ngắt lao vào, đẩy lính rồi đảo gank."),
    ("Yasuo", "Đánh Yasuo: tích lốc trước khi trade, dùng W chặn skill quan trọng."),
    ("Yone", "Đánh Yone: dùng E cấu máu an toàn, đừng E quá sâu khi không có tầm nhìn."),
    ("Zed", "Đánh Zed: cấu máu bằng W E Q, giữ W để thoát khi rừng địch gank."),
    ("Lux", "Đánh Lux: giữ Q để tự bảo vệ, đừng spam Q hụt rồi bị lao vào."),
    ("Jinx", "Đánh Jinx: giữ vị trí ngoài rìa combat, đặt E chặn đường lao vào."),
    ("KaiSa", "Đánh KaiSa: ưu tiên nâng cấp Q sớm, chỉ R khi chắc chắn dứt điểm được."),
    ("Ezreal", "Đánh Ezreal: xen kẽ đánh thường giữa các Q, giữ E né chiêu khống chế."),
    ("Caitlyn", "Đánh Caitlyn: tận dụng tầm xa ép lính dưới trụ, đặt bẫy sau trụ địch."),
    ("LeeSin", "Đánh Lee Sin: ép giao tranh sớm trước phút 15, tìm góc đá chủ lực."),
    ("Darius", "Đánh Darius: kéo E khi địch định bỏ chạy, tích đủ 5 nội tại mới R."),
    ("Garen", "Đánh Garen: trade ngắn bằng Q E rồi lùi hồi máu, canh R kết liễu."),
    ("Aatrox", "Đánh Aatrox: giữ khoảng cách rìa Q1 Q2, dùng E chỉnh góc trúng ngọt."),
    ("Jhin", "Đánh Jhin: tận dụng viên đạn thứ 4 cấu rỉa rồi lùi lại nạp đạn, đặt bẫy E ở bụi tránh gank, mở R từ xa khi team bắt được địch."),
    ("Malphite", "Đánh Malphite: đỡ đòn mở giao tranh, giữ chiêu cuối cho lúc cả team vào, đừng dùng để chạy một mình."),
    ("Jax", "Đánh Jax: cộng dồn đánh thường trước khi vào, giữ khống chế cho lúc địch định rút."),
    ("Sylas", "Đánh Sylas: vào sau khi đồng đội mở, giữ khống chế cho chủ lực địch, đánh dài khi còn máu để hồi."),
    ("Ornn", "Đánh Ornn: đỡ đòn mở giao tranh, dùng khống chế giữ chân chủ lực, đi cùng team thay vì farm lẻ."),
    ("Sion", "Đánh Sion: đỡ đòn mở giao tranh, dùng khống chế giữ chân chủ lực, đừng để bị kéo vào đánh tay đôi một mình."),
    ("Gwen", "Đánh Gwen: ép đánh tay đôi khi có chiêu, đừng lao vào khi địch còn khống chế."),
    ("Ashe", "Đánh Ashe: giữ vị trí sau lính, dùng chiêu làm chậm mở giao tranh từ xa, đừng đứng gần."),
    ("KogMaw", "Đánh Kog'Maw: cấu máu từ sau lính, giữ vị trí xa và chỉ vào khi có người đỡ đòn."),
    ("Varus", "Đánh Varus: cấu máu bằng chiêu từ xa, giữ khống chế cho lúc địch lao vào, đừng đứng yên khi channel."),
];

/// Python `CHAMP_ENEMY_TIPS` (lol_coach.py).
pub const CHAMP_ENEMY_TIPS: &[(&str, &str)] = &[
    ("Zed", "Gặp Zed: giữ skill khống chế cho lúc Zed R ra sau lưng, lên Giáp Tay sớm."),
    ("Yasuo", "Gặp Yasuo: đánh thường phá giáp nội tại trước khi dồn sát thương."),
    ("Yone", "Gặp Yone: né Q3 lốc và cẩn thận tầm băng vào từ bóng E."),
    ("Blitzcrank", "Gặp Blitzcrank: luôn đứng sau lính, mất lính còn hơn dính Q."),
    ("Thresh", "Gặp Thresh: giữ lính che góc Q, cẩn thận đèn lồng gọi rừng."),
    ("Morgana", "Gặp Morgana: né Q trói 3 giây, nhớ khiên đen E chặn khống chế."),
    ("Fizz", "Gặp Fizz: đừng đứng gần khi Fizz còn E, lên Đồng Hồ Cát sớm."),
    ("Akali", "Gặp Akali: tránh đánh nhau trong bom khói W, lên Máy Quét."),
    ("Katarina", "Gặp Katarina: tránh đứng gần dao rơi dưới đất, giữ khống chế ngắt R."),
    ("Darius", "Gặp Darius: đánh ngắn rồi rút, tuyệt đối không để tích đủ 5 cộng dồn."),
    ("Draven", "Gặp Draven: đừng trade tay đôi đầu game, gọi rừng ép mất rìu."),
    ("Evelynn", "Gặp Evelynn: cắm mắt kiểm soát ở bãi quái rừng thay vì bụi sông."),
    ("Shaco", "Gặp Shaco: cắm mắt bãi đầu để biết hướng khởi đầu, đừng dọn rừng một mình khi máu thấp."),
    ("Nidalee", "Gặp Nidalee: đừng để bị cướp bãi đầu game, gọi đường gần hỗ trợ khi Nidalee xâm lấn."),
    ("Kindred", "Gặp Kindred: giữ bãi có dấu ấn, cắm mắt chỗ đó và chờ Kindred tới để bắt."),
    ("Graves", "Gặp Graves: đừng giao tranh rừng 1v1 đầu game, Graves dọn nhanh và cướp bãi rất mạnh."),
    ("Malphite", "Gặp Malphite: tản ra khi Malphite lên 6, đừng đứng chụm để ăn chiêu cuối khống chế."),
    ("Jax", "Gặp Jax: đánh ngắn rồi lùi trước khi Jax cộng dồn, giữ khống chế cho lúc hắn lao vào."),
    ("Sylas", "Gặp Sylas: né chiêu lao vào, giữ khống chế khi hắn hồi máu, đừng đánh tay đôi lâu."),
    ("Ornn", "Gặp Ornn: đánh ngắn rồi lùi, cẩn thận khống chế mở giao tranh, đừng đứng chụm khi Ornn còn chiêu cuối."),
    ("Sion", "Gặp Sion: né chiêu khống chế tầm xa, đánh ngắn rồi lùi khi Sion còn máu."),
    ("Galio", "Gặp Galio: tản ra trước chiêu mở giao tranh, ép khi Galio đã dùng chiêu khống chế."),
    ("Rell", "Gặp Rell: đứng sau lính, giữ Tốc Biến cho lúc Rell lao vào mở giao tranh."),
    ("Ashe", "Gặp Ashe: không đứng thành hàng, giữ Tốc Biến cho chiêu mở giao tranh tầm xa."),
    ("Varus", "Gặp Varus: né chiêu khống chế tầm xa, không đứng thành hàng, ép khi Varus đang channel."),
    ("KogMaw", "Gặp Kog'Maw: ép sớm trước khi đủ đồ, đừng đứng trong tầm cấu máu tầm xa."),
    ("Corki", "Gặp Corki: đừng đứng trong tầm cấu máu, giữ khống chế cho lúc Corki lao vào."),
    ("Xerath", "Gặp Xerath: không đứng thành hàng, né chiêu cấu máu tầm xa rồi ép khi hết chiêu."),
    ("Ziggs", "Gặp Ziggs: không đứng chụm, né bom và ép khi hắn đã dùng chiêu."),
    ("Heimerdinger", "Gặp Heimerdinger: phá trụ phụ trước khi đánh, đừng đứng trong tầm pháo."),
    ("Zyra", "Gặp Zyra: đừng đứng trong vùng cây, né khống chế rồi ép khi hết hạt."),
    ("Veigar", "Gặp Veigar: ép sớm trước khi cộng dồn, né vùng khống chế."),
    ("Vayne", "Gặp Vayne: giữ khống chế cho lúc Vayne lăn vào, đừng đuổi theo khi hắn còn Tốc Biến."),
    ("KaiSa", "Gặp KaiSa: không đứng thành hàng, giữ khống chế cho lúc KaiSa lao vào."),
];

/// Python `JUNGLE_SELF_TIPS` (lol_coach.py).
pub const JUNGLE_SELF_TIPS: &[(&str, &str)] = &[
    ("LeeSin", "Rừng Lee Sin: mạnh nhất đầu game, gank cấp 3 hoặc xâm lấn sớm, hết nhịp thì chuyển sang tìm góc đá chủ lực."),
    ("Graves", "Rừng Graves: dọn nhanh, cướp bãi địch khi biết vị trí rừng địch, nạp đạn trước mỗi lần vào gank."),
    ("Kayn", "Rừng Kayn: farm nhanh để có dạng, đánh tướng cận chiến thì chọn Đỏ, nhiều tướng xa thì chọn Xanh."),
    ("Elise", "Rừng Elise: gank cấp 3 bằng kén E, giữ dạng nhện đánh bãi để hồi máu, mạnh nhất trước phút 15."),
    ("Viego", "Rừng Viego: vào giao tranh sau khi có mạng đầu để nhập xác reset, đừng mở giao tranh khi một mình."),
    ("Khazix", "Rừng Kha'Zix: săn mục tiêu đứng lẻ, ưu tiên tiến hoá Q hoặc R, tránh giao tranh trước đám đông."),
    ("Nidalee", "Rừng Nidalee: dọn bãi bằng dạng báo để giữ tốc độ, cấu Q từ xa trước khi gank, cướp bãi địch thường xuyên."),
    ("Amumu", "Rừng Amumu: dọn rừng chậm đầu game, gank sau cấp 6 bằng R, luôn đi cùng team trước mục tiêu."),
    ("Warwick", "Rừng Warwick: gank cấp 3 rất mạnh, đuổi theo đường máu thấp, R khống chế mục tiêu cho đồng đội."),
    ("MasterYi", "Rừng Master Yi: farm ổn định tới hai món, chỉ vào giao tranh sau khi địch đã dùng khống chế."),
];

/// Python `SUP_PLAN` (lol_coach.py).
pub const SUP_PLAN: &[(&str, &str)] = &[
    ("enchanter", "kiểu bảo vệ và hồi phục: cấp 1 có thể giữ máu và chiêu bảo vệ, cấu nhẹ khi địch đánh lính. Thường giữ lính gần trụ nhà để ADC farm an toàn, đẩy nhanh chỉ khi muốn về mua đồ"),
    ("engage", "kiểu mở giao tranh: cấp 1 nên cân nhắc đứng sau lính, chờ cấp 2 để vào cùng ADC. Có thể giữ lính ở giữa đường để địch bước lên, chỉ đẩy nhanh khi muốn cắm mắt"),
    ("pick", "kiểu bắt lẻ: cấp 1 nên cân nhắc cấu máu từ bụi, giữ chiêu bắt cho lúc địch bước lên. Có thể giữ lính gần trụ nhà để địch phải bước ra mới có đường bắt"),
    ("poke", "kiểu cấu máu: cấp 1 có thể cấu máu địch khi đánh lính để ép họ lùi. Thường đẩy lính nhanh hơn để ép trụ, rồi về mua đồ khi lính đã vào trụ địch"),
];

/// Python `SUP_VS` (lol_coach.py).
pub const SUP_VS: &[(&str, &str)] = &[
    ("leona", "Leona có thể lao vào từ cấp 2, nên đứng sau lính và giữ khoảng cách khi chiêu E của họ sẵn sàng"),
    ("nautilus", "Nautilus móc từ bụi, nên cân nhắc đứng lệch đường lính và cắm mắt bụi đường trước"),
    ("alistar", "Alistar có thể húc rồi hất từ cấp 2, nên tránh đứng sát đường lính khi họ đủ năng lượng"),
    ("thresh", "Thresh móc rồi kéo ADC, có thể giữ lính che đường móc và để ý đèn lồng"),
    ("blitzcrank", "Blitzcrank kéo từ bụi, nên đứng sau lính và để ý lượt Q của họ trước khi bước lên"),
    ("pyke", "Pyke móc xuyên lính, nên cân nhắc đứng xa ADC và cắm mắt bụi để không bị kéo"),
    ("morgana", "Morgana trói bằng Q, có thể đứng lệch đường chiêu và giữ khống chế cho lúc địch lao vào"),
    ("lux", "Lux trói và cấu máu từ xa, có thể đứng sau lính và né Q trước khi giao tranh"),
    ("zyra", "Zyra đặt hạt và cấu máu, nên cân nhắc tránh vùng cây và không đứng yên trong tầm E"),
    ("brand", "Brand cấu máu rồi đốt, có thể giữ khoảng cách khỏi lính khi Q của họ sẵn sàng"),
    ("xerath", "Xerath cấu máu tầm xa, nên cân nhắc đứng sau lính và né chiêu E và Q của họ"),
    ("velkoz", "Vel'Koz cấu máu tầm xa, có thể né chiêu Q và đứng ngoài tầm của họ"),
    ("karma", "Karma cấu máu khi đang trên lane, có thể trade ngược lúc Q của họ hồi"),
    ("soraka", "Soraka thiên về hồi phục, có thể ép trade ngắn lúc chiêu hồi và cân nhắc Giảm Hồi Máu sớm"),
    ("nami", "Nami hồi và khống chế, có thể ép trade khi bong bóng Q của họ hồi chiêu"),
    ("janna", "Janna thiên về phòng thủ, có thể trade ngắn lúc chiêu hồi, cẩn thận khi gió thổi ngược"),
    ("lulu", "Lulu cấu máu và bảo vệ, có thể ép trade lúc chiêu hồi và để ý biến hình"),
    ("sona", "Sona cấu máu liên tục, nên cân nhắc né Q và trade ngược khi cô ấy dùng chiêu"),
    ("milio", "Milio hồi và tăng tầm đánh, có thể ép trade khi chiêu hồi và để ý khiên"),
    ("braum", "Braum đánh ngắn để cộng dồn dấu, nên cân nhắc tránh để đủ 4 dấu"),
    ("rell", "Rell có thể lao vào mở giao tranh, nên đứng sau lính và để ý khi cô ấy lên cấp 2"),
    ("rakan", "Rakan lao và bay cùng đồng đội, có thể giữ khoảng cách khi E hồi chiêu"),
    ("bard", "Bard nhiều khống chế và đồng hành, nên cân nhắc cắm mắt bụi và để ý đường tắt"),
    ("taric", "Taric chờ hồi chiêu rồi vào, có thể ép trade khi chiêu E của họ hồi"),
    ("seraphine", "Seraphine cấu máu từ xa, có thể né Q và cân nhắc trade ngược sau lượt đánh"),
    ("yuumi", "Yuumi bám ADC, có thể cân nhắc ép trade vào ADC khi chiêu của họ hồi"),
    ("zilean", "Zilean đặt bom cấu máu, nên cân nhắc né bom và không đứng trong vùng bom"),
    ("renata", "Renata có thể đẩy lùi và hồi, nên giữ khoảng cách khi chiêu E của họ hồi"),
];

/// Python `SUP_FIGHT` (lol_coach.py).
pub const SUP_FIGHT: &[(&str, &str)] = &[
    ("enchanter", "có thể giữ chiêu bảo vệ cho chủ lực, đứng sau ADC và dùng chiêu cuối khi đồng đội sắp chết"),
    ("engage", "có thể mở giao tranh khi cả team có mặt, nhắm mục tiêu mỏng nhất và giữ chiêu cuối cho lúc quyết định"),
    ("pick", "có thể nhắm mục tiêu mỏng nhất để bắt, hiệu quả hơn khi địch đứng lệch khỏi tuyến đầu"),
    ("poke", "có thể cấu máu từ xa và giữ khống chế cho người lao vào"),
];

/// Python `SUP_ULT_TIPS` (lol_coach.py).
pub const SUP_ULT_TIPS: &[(&str, &str)] = &[
    ("enchanter", "chiêu cuối có thể giữ cho chủ lực của team"),
    ("engage", "chiêu cuối có thể dùng mở giao tranh khi ADC đã sẵn sàng"),
    ("pick", "chiêu cuối có thể dùng cho mục tiêu mỏng nhất của địch"),
    ("poke", "chiêu cuối có thể dùng khi địch dồn lại để dồn sát thương"),
];


#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::*;

    #[test]
    fn champ_tip_matches_loosely() {
        // Python: live API display names ("Lee Sin", "Kha'Zix") match keys "LeeSin", "Khazix"
        assert!(champ_tip(CHAMP_SELF_TIPS, "Lee Sin").unwrap().starts_with("Đánh Lee Sin:"));
        assert!(champ_tip(JUNGLE_SELF_TIPS, "Kha'Zix").unwrap().starts_with("Rừng Kha'Zix:"));
        assert!(champ_tip(CHAMP_SELF_TIPS, "Kai'Sa").unwrap().starts_with("Đánh KaiSa:"));
        assert_eq!(champ_tip(CHAMP_SELF_TIPS, "Teemo"), None);
        assert_eq!(champ_tip(CHAMP_SELF_TIPS, "' "), None);
        assert_eq!(norm("Kha'Zix"), "KhaZix");
        assert_eq!(norm("Nunu & Willump"), "NunuWillump");
    }

    #[test]
    fn jungle_meta_table() {
        assert_eq!(JUNGLE_META.len(), 41);
        let g = jg_meta("Graves").unwrap();
        assert_eq!((g.style, g.plan, g.start, g.scuttle, g.gank, g.speed), ("fighter", "full", "red", true, "end", "fast"));
        assert_eq!(jg_meta("Lee Sin").unwrap().plan, "3camp");
        assert_eq!(jg_meta("Bel'Veth").unwrap().speed, "fast");
        assert!(jg_meta("Teemo").is_none());
        for (_, m) in JUNGLE_META {
            assert!(route_order(m.plan, m.start).is_some(), "{m:?}");
            assert!(lookup(CLEAR_SEC, m.speed).is_some());
            assert!(lookup(JG_STYLE_TIPS, m.style).is_some());
        }
    }

    #[test]
    fn jg_clear_tips_match_python_fstrings() {
        let first = format!(
            "Giờ hồi bãi: bãi nhỏ {} giây, bùa {} phút, Cua {} giây sau khi bị ăn. Nhớ giờ dọn để quay lại đúng lúc.",
            SMALL_CAMP_RESPAWN as i64,
            BUFF_RESPAWN as i64 / 60,
            SCUTTLE_RESPAWN as i64
        );
        assert_eq!(JG_CLEAR_TIPS[0].1, first);
        assert_eq!(FULL_CLEAR_GOLD, CAMP_GOLD.iter().map(|(_, g)| g).sum::<i64>());
        assert!(JG_CLEAR_TIPS[5].1.contains(&format!("khoảng {FULL_CLEAR_GOLD} tiền")));
    }

    #[test]
    fn support_tables() {
        assert_eq!(sup_class_of("leona"), Some("engage"));
        assert_eq!(sup_class_of("velkoz"), Some("poke"));
        assert_eq!(sup_class_of("lulu"), Some("enchanter"));
        assert_eq!(sup_class_of("garen"), None);
        for (cls, _) in SUP_CLASS_NAMES {
            assert!(lookup(SUP_PLAN, *cls).is_some() && lookup(SUP_FIGHT, *cls).is_some() && lookup(SUP_ULT_TIPS, *cls).is_some());
            assert!(lookup(SUP_BUILD, *cls).is_some());
        }
        assert_eq!(SUP_VS.len(), 28);
        assert_eq!(lookup(SUP_SPELL_CD, "SummonerExhaust"), Some(("Kiệt Sức", 240)));
    }

    #[test]
    fn small_maps() {
        assert_eq!(camp_pos("CHAOS", "krugs"), Some((6300, 12250)));
        assert_eq!(lookup(POS_KEYS, "2"), Some("JUNGLE"));
        assert_eq!(lookup(LANE_SIDE, "MIDDLE"), None);
        assert!(is_tank("Tahm Kench") && is_tank("K'Sante") && !is_tank("Garen"));
        assert!(is_healer("Dr. Mundo"));
        assert!(is_assassin_lower("khazix"));
        // expanded for ranked SR coaching: wave control, soul/Baron setup, vision denial, conceding
        assert_eq!(MACRO_LESSONS.len(), 17);
        assert_eq!(JUNGLE_MACRO_LESSONS.len(), 13);
        assert_eq!(DEATH_ADVICE.len(), 6);
    }
}
