//! Draft data tables (draft_coach.py lines 69-430). Python keeps several as whitespace text tables
//! parsed at import (`_ROLE_TABLE`, `_COUNTER_TABLE`, `_COMBO_TABLE`): the TEXT is ported verbatim
//! as `const &str` (copied by script from draft_coach.py) with the same tiny parsers, so diffs
//! against Python stay readable.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use lc_ddragon::champions::norm;
use serde_json::Value;

pub const ROLES: [&str; 5] = ["TOP", "JUNGLE", "MIDDLE", "BOTTOM", "UTILITY"];
/// Python `DEBOUNCE_SEC` (72).
pub const DEBOUNCE_SEC: f64 = 2.0;
/// Python `COOLDOWN_SEC` (73).
pub const COOLDOWN_SEC: f64 = 8.0;
/// Python `META_PATCH` (74).
pub const META_PATCH: &str = "26.23";

/// Python `DRAFT_DIR` (69): `~/lol_coach_logs/draft`.
pub fn draft_dir() -> PathBuf {
    lc_core::paths::draft_dir()
}

/// Python `ROLE_VI` (71). Unknown role -> "".
pub fn role_vi(role: &str) -> &'static str {
    match role {
        "TOP" => "đường trên",
        "JUNGLE" => "đi rừng",
        "MIDDLE" => "đường giữa",
        "BOTTOM" => "xạ thủ",
        "UTILITY" => "hỗ trợ",
        _ => "",
    }
}

/// Python `_ROLE_CODES` (94).
fn role_code(c: char) -> Option<&'static str> {
    match c {
        'T' => Some("TOP"),
        'J' => Some("JUNGLE"),
        'M' => Some("MIDDLE"),
        'B' => Some("BOTTOM"),
        'S' => Some("UTILITY"),
        _ => None,
    }
}

/// Python `_ROLE_TABLE` (95), verbatim. "Name:codes", T=TOP J=JUNGLE M=MIDDLE B=BOTTOM S=UTILITY.
pub const ROLE_TABLE: &str = r#"
Aatrox:T Ahri:M Akali:MT Akshan:MT Alistar:S Ambessa:TJ Amumu:JS Anivia:M Annie:MS Aphelios:B
Ashe:BS AurelionSol:M Aurora:MT Azir:M Bard:S Belveth:J Blitzcrank:S Brand:SMJ Braum:S Briar:J
Caitlyn:B Camille:T Cassiopeia:MT Chogath:TM Corki:M Darius:T Diana:JM DrMundo:TJ Draven:B
Ekko:JM Elise:J Evelynn:J Ezreal:B Fiddlesticks:JS Fiora:T Fizz:M Galio:MS Gangplank:T Garen:T
Gnar:T Gragas:JTS Graves:J Gwen:TJ Hecarim:J Heimerdinger:MST Hwei:MS Illaoi:T Irelia:TM Ivern:J
Janna:S JarvanIV:J Jax:TJ Jayce:TM Jhin:B Jinx:B KSante:T Kaisa:B Kalista:B Karma:SM Karthus:JM
Kassadin:M Katarina:M Kayle:TM Kayn:J Kennen:T Khazix:J Kindred:J Kled:T KogMaw:B Leblanc:M
LeeSin:J Leona:S Lillia:J Lissandra:M Locke:MJ Lucian:BM Lulu:S Lux:SM Malphite:TS Malzahar:M
Maokai:SJT MasterYi:J Mel:MS Milio:S MissFortune:B MonkeyKing:JT Mordekaiser:T Morgana:SJ
Naafiri:M Nami:S Nasus:T Nautilus:S Neeko:MS Nidalee:J Nilah:B Nocturne:J Nunu:J Olaf:TJ
Orianna:M Ornn:T Pantheon:STM Poppy:STJ Pyke:S Qiyana:MJ Quinn:T Rakan:S Rammus:J RekSai:J
Rell:S Renata:S Renekton:T Rengar:JT Riven:T Rumble:TM Ryze:MT Samira:B Sejuani:J Senna:SB
Seraphine:SB Sett:TS Shaco:JS Shen:TS Shyvana:J Singed:T Sion:T Sivir:B Skarner:JT Smolder:BM
Sona:S Soraka:S Swain:SMB Sylas:MJ Syndra:M TahmKench:TS Taliyah:JM Talon:MJ Taric:S Teemo:T
Thresh:S Tristana:BM Trundle:JT Tryndamere:T TwistedFate:M Twitch:BJ Udyr:JT Urgot:T Varus:BM
Vayne:BT Veigar:MB Velkoz:SM Vex:M Vi:J Viego:J Viktor:M Vladimir:MT Volibear:TJ Warwick:JT
Xayah:B Xerath:SM XinZhao:J Yasuo:MTB Yone:MT Yorick:T Yunara:B Yuumi:S Zaahen:T Zac:JT Zed:MJ
Zeri:B Ziggs:BM Zilean:SM Zoe:M Zyra:SJ
"#;

/// Python `_COUNTER_TABLE` (123), verbatim. "ROLE Enemy: Counter = why; Counter = why".
pub const COUNTER_TABLE: &str = r#"
TOP Darius: Vayne = thả diều tầm xa, Darius khó áp sát để cộng dồn; Quinn = cấu tầm xa, E đẩy lùi phá nhịp kéo E; Kennen = đánh từ xa, không cho Darius đổi máu dài; Gnar = tầm xa dạng nhỏ, né được đòn kéo
TOP Garen: Vayne = thả diều và sát thương chuẩn, Garen không chạm được; Teemo = mù đánh thường, cấu máu liên tục; Kennen = đánh từ xa, khống chế ngắt E xoay; Quinn = tầm xa, không cho Garen đổi máu
TOP Fiora: Malphite = giảm tốc đánh, khống chế chặn nhịp đâm điểm yếu; Poppy = W chặn lướt, giáp dày; Pantheon = choáng điểm và mạnh đầu game; Kennen = tầm xa, choáng diện rộng
TOP Camille: Jax = E né đánh thường, mạnh khi Camille vào; Renekton = mạnh đầu, ép trước khi Camille mạnh lên; Poppy = W chặn E bám tường
TOP Irelia: Malphite = giáp và giảm tốc đánh, R khống chế; Warwick = hồi máu, đấu dài thắng; Volibear = chịu đòn tốt, khống chế khi Irelia lao vào
TOP Jax: Malphite = giảm tốc đánh vô hiệu nội tại Jax; Pantheon = mạnh sớm, choáng điểm; Teemo = mù đánh thường, thả diều
TOP Riven: Renekton = W choáng ngắt combo, mạnh hơn đầu game; Poppy = W chặn lướt; Malphite = giáp dày, Riven khó đổi máu
TOP Yasuo: Malphite = giáp dày và R khống chế, Yasuo khó đổi máu; Renekton = mạnh đầu, choáng ngắt; Pantheon = khiên E chặn đòn trước mặt, cấu W
TOP Yone: Malphite = giáp dày, giảm tốc đánh; Renekton = ép sớm, choáng ngắt; Pantheon = khiên E và mạnh đầu game
TOP Aatrox: Fiora = W đỡ được Q hất tung, đâm điểm yếu xuyên giáp; Irelia = lướt né vùng Q ngọt; Vayne = thả diều, sát thương chuẩn
TOP Malphite: Mordekaiser = sát thương phép xuyên giáp Malphite; Kennen = tầm xa, sát thương phép; Gwen = sát thương phép và theo phần trăm máu
TOP Ornn: Fiora = đâm điểm yếu sát thương chuẩn theo máu; Vayne = sát thương chuẩn theo máu; Gwen = phần trăm máu, W chặn khống chế từ xa
TOP Sion: Fiora = sát thương theo phần trăm máu; Vayne = sát thương chuẩn, thả diều Q; Trundle = R hút giáp và máu của tank
TOP Mordekaiser: Fiora = W đỡ Q và R, đổi máu nhanh; Vayne = thả diều, sát thương chuẩn; Olaf = R miễn khống chế, đấu tay đôi tốt
TOP Nasus: Teemo = mù đánh thường, không cho Nasus tích Q; Darius = ép rất mạnh đầu game; Quinn = tầm xa, cấu máu khi Nasus farm
TOP Teemo: Pantheon = W choáng điểm, sát thương sớm; Jayce = tầm xa hơn, cấu Q; Gnar = tầm xa, chịu đòn tốt hơn
TOP Sett: Vayne = thả diều, sát thương chuẩn; Quinn = tầm xa, đẩy lùi; Teemo = mù đánh thường, cấu máu
TOP Gnar: Irelia = lướt qua lính áp sát; Jayce = tầm xa hơn, cấu Q; Kennen = cơ động, sát thương phép
TOP Kennen: Jayce = tầm xa hơn và cấu mạnh; Gnar = tầm xa, chịu đòn tốt; Irelia = lướt qua lính áp sát
TOP Jayce: Irelia = lướt áp sát khi Jayce hết E; Pantheon = mạnh sớm, choáng điểm; Renekton = áp sát và chịu đòn tốt
TOP Renekton: Quinn = tầm xa, Renekton khó áp sát; Vayne = sát thương chuẩn, lật kèo khi giữa trận; Malphite = giáp dày, Renekton mất sức mạnh nhanh
TOP Gwen: Jayce = tầm xa, cấu máu ngoài vùng W; Kennen = tầm xa, sát thương phép; Pantheon = ép sớm, choáng
TOP Tryndamere: Malphite = giảm tốc đánh và giáp, R khống chế; Teemo = mù đánh thường; Pantheon = choáng điểm, mạnh sớm
TOP KSante: Vayne = sát thương chuẩn theo máu; Fiora = đâm điểm yếu theo máu; Gwen = phần trăm máu
TOP Illaoi: Fiora = cơ động né E, đổi máu nhanh; Vayne = thả diều ngoài vòi; Quinn = tầm xa, cơ động
TOP Volibear: Vayne = thả diều, sát thương chuẩn; Quinn = tầm xa, E đẩy lùi; Kennen = đánh từ xa
TOP Urgot: Fiora = né được kéo, đâm điểm yếu; Vayne = thả diều; Kennen = tầm xa, sát thương phép
TOP Shen: Gwen = phần trăm máu, đấu dài tốt; Vayne = sát thương chuẩn; Mordekaiser = sát thương phép, R cô lập Shen
TOP Kayle: Darius = ép rất mạnh khi Kayle còn yếu; Renekton = áp sát sớm; Pantheon = ép sớm, choáng điểm
JUNGLE LeeSin: Rammus = gai phản sát thương, khống chế; Warwick = hồi máu, bám đuổi; Volibear = chịu đòn, khống chế khi Lee lao vào
JUNGLE MasterYi: Rammus = khiêu khích và phản sát thương; Poppy = khống chế, chịu đòn; Amumu = trói diện rộng bắt Yi
JUNGLE Graves: Rammus = giáp dày, khống chế; Warwick = hồi máu, đấu bãi tốt; Nocturne = R tắt tầm nhìn, áp sát
JUNGLE Khazix: Warwick = bám đuổi và hồi máu; LeeSin = mạnh sớm, xâm lấn; Rammus = giáp, khống chế
JUNGLE Kayn: Elise = mạnh sớm trước khi Kayn chuyển dạng; LeeSin = xâm lấn sớm; Nidalee = cướp rừng, ép tốc độ farm
JUNGLE Hecarim: Poppy = W chặn lướt lao vào; Elise = choáng kén, mạnh sớm; Rammus = giáp, khiêu khích
JUNGLE Viego: Warwick = đấu dài, hồi máu; Elise = ép sớm; Rammus = phản sát thương
JUNGLE Evelynn: LeeSin = xâm lấn khi Evelynn còn yếu trước 6; Warwick = bám đuổi; Nidalee = cướp rừng sớm
JUNGLE Vi: Poppy = W chặn lướt; Elise = mạnh sớm, choáng; LeeSin = đổi máu sớm tốt
JUNGLE JarvanIV: Poppy = W chặn EQ; Elise = mạnh sớm; Warwick = hồi máu, đấu dài
JUNGLE Amumu: Nidalee = cướp rừng, Amumu dọn rừng chậm; Kindred = xâm lấn, ép dấu ấn; Graves = đánh sớm, dọn nhanh
JUNGLE Sejuani: Graves = xâm lấn, dọn nhanh; Kindred = ép rừng sớm; Nidalee = cướp rừng
JUNGLE Nocturne: LeeSin = xâm lấn sớm; Elise = ép sớm; Warwick = đấu bãi tốt
JUNGLE Rammus: Nidalee = sát thương phép, cướp rừng; Kindred = tầm xa, ép rừng; Elise = sát thương phép, choáng
JUNGLE Warwick: Kindred = R ngăn chết, thả diều; Nidalee = cướp rừng, cấu Q; Graves = mạnh sớm
JUNGLE Elise: Warwick = hồi máu, chịu đòn; LeeSin = đổi máu sớm; Rammus = phản sát thương
JUNGLE Shaco: Warwick = ngửi được máu thấp, bám đuổi; Rammus = giáp, khống chế; Elise = choáng, mạnh sớm
JUNGLE Briar: Poppy = khống chế, chặn lướt; Rammus = khiêu khích; Elise = thả diều, choáng
JUNGLE Nidalee: LeeSin = xâm lấn sớm; Rammus = giáp dày; Warwick = hồi máu, đuổi theo
JUNGLE Lillia: LeeSin = đánh sớm; Rammus = bám đuổi, giáp dày
MIDDLE Zed: Lissandra = R tự đóng băng, khống chế khi Zed lao vào; Malzahar = R áp chế, khiên nội tại; Vex = nội tại làm sợ hãi khi Zed lướt
MIDDLE Yasuo: Annie = choáng, sát thương dồn từ xa; Vex = phạt lướt bằng sợ hãi; Malzahar = R áp chế, đẩy lính tốt
MIDDLE Yone: Vex = phạt lướt bằng sợ hãi; Malzahar = R áp chế, khiên nội tại; Annie = choáng ngắt E
MIDDLE Ahri: Galio = kháng phép, khiêu khích; Kassadin = kháng phép, nhảy theo R
MIDDLE Katarina: Malzahar = R áp chế ngắt R Katarina; Vex = sợ hãi khi Katarina lướt; Galio = kháng phép, khiêu khích
MIDDLE Akali: Galio = kháng phép, khiêu khích; Malzahar = R áp chế; Vex = phạt lướt
MIDDLE Fizz: Lissandra = khống chế, R tự cứu; Vex = phạt lướt; Galio = chịu đòn phép
MIDDLE Leblanc: Malzahar = khiên nội tại chặn dồn sát thương; Kassadin = kháng phép, mạnh sau 6; Galio = kháng phép
MIDDLE Syndra: Fizz = E né chiêu, áp sát; Yasuo = W chặn chiêu; Kassadin = kháng phép
MIDDLE Orianna: Fizz = áp sát, né bóng; Zed = áp sát, đẩy lính; Kassadin = kháng phép, cơ động
MIDDLE Veigar: Yasuo = W chặn chiêu; Kassadin = nhảy ra khỏi lồng; Fizz = E né
MIDDLE Lux: Zed = áp sát, né Q; Yasuo = W chặn Q và R; Fizz = E né chiêu
MIDDLE Xerath: Fizz = áp sát nhanh; Zed = áp sát, Xerath không thoát; Kassadin = nhảy liên tục
MIDDLE Viktor: Yasuo = W chặn chiêu; Fizz = áp sát; Kassadin = kháng phép
MIDDLE TwistedFate: Zed = ép đường; Talon = ép đường và đi theo khi TF dùng R; Fizz = áp sát
MIDDLE Annie: Xerath = tầm xa hơn hẳn; Lux = tầm xa; Kassadin = kháng phép
MIDDLE Malzahar: Kassadin = kháng phép; Ekko = đổi máu và tránh R bằng R; Fizz = E né
MIDDLE Kassadin: Talon = ép đường trước cấp 6; Pantheon = mạnh sớm; Zed = ép đường
MIDDLE Talon: Malzahar = áp chế, khiên; Lissandra = khống chế; Vex = phạt lướt
MIDDLE Qiyana: Vex = phạt lướt; Lissandra = khống chế; Malzahar = áp chế
MIDDLE Ekko: Vex = phạt lướt; Malzahar = áp chế; Lissandra = khống chế
MIDDLE Irelia: Annie = choáng ngắt; Malzahar = áp chế
MIDDLE Diana: Vex = phạt lướt; Malzahar = áp chế
BOTTOM Draven: Caitlyn = tầm xa hơn, cấu an toàn; Ezreal = E né, an toàn
BOTTOM Vayne: Caitlyn = tầm xa ép sớm; Draven = ép đầu game mạnh; Lucian = mạnh sớm
BOTTOM Jinx: Draven = ép sớm; Lucian = mạnh sớm; Caitlyn = tầm xa
BOTTOM KogMaw: Draven = ép sớm; Lucian = mạnh sớm, cơ động; Caitlyn = tầm xa
BOTTOM Aphelios: Lucian = mạnh sớm; Draven = ép sớm; Caitlyn = tầm xa
BOTTOM Kaisa: Caitlyn = tầm xa ép sớm; Draven = mạnh đầu game
BOTTOM Ezreal: Draven = ép sớm; Lucian = áp sát
BOTTOM Twitch: Caitlyn = tầm xa; Draven = ép sớm; Lucian = mạnh sớm
BOTTOM Samira: Ashe = khống chế, thả diều; Caitlyn = tầm xa; Jhin = W trói từ xa
BOTTOM Jhin: Samira = áp sát; Draven = ép sớm
BOTTOM Nilah: Caitlyn = tầm xa; Ashe = thả diều; Ziggs = đẩy lính, cấu từ xa
BOTTOM Smolder: Draven = ép trước khi Smolder cộng dồn; Caitlyn = tầm xa; Lucian = mạnh sớm
UTILITY Blitzcrank: Morgana = khiên đen chặn kéo; Braum = E chặn Q, chịu đòn
UTILITY Thresh: Morgana = khiên đen chặn kéo; Braum = E chặn Q
UTILITY Pyke: Morgana = khiên đen chặn kéo; Braum = chặn Q; Leona = chịu đòn, khống chế
UTILITY Leona: Morgana = khiên đen chặn khống chế; Janna = đẩy lùi khi Leona lao vào; Braum = chặn và chịu đòn
UTILITY Nautilus: Morgana = khiên đen; Janna = đẩy lùi; Braum = chặn chiêu
UTILITY Alistar: Janna = đẩy lùi, khiên; Morgana = khiên đen
UTILITY Rakan: Leona = khống chế khi Rakan lao vào; Nautilus = bắt Rakan; Morgana = khiên đen
UTILITY Soraka: Leona = khống chế cứng, áp sát; Blitzcrank = kéo bắt Soraka; Pyke = dồn sát thương
UTILITY Yuumi: Leona = ép xạ thủ đi kèm; Nautilus = khống chế; Pyke = dồn sát thương
UTILITY Lulu: Nautilus = khống chế cứng; Leona = áp sát
UTILITY Janna: Xerath = cấu tầm xa; Lux = cấu tầm xa; Brand = cấu và sát thương
UTILITY Sona: Leona = áp sát, Sona mỏng; Nautilus = khống chế; Blitzcrank = kéo bắt
UTILITY Lux: Blitzcrank = kéo bắt; Pyke = dồn sát thương; Leona = áp sát
UTILITY Xerath: Leona = áp sát; Nautilus = khống chế; Blitzcrank = kéo
UTILITY Brand: Leona = áp sát; Blitzcrank = kéo; Nautilus = khống chế
UTILITY Senna: Leona = áp sát; Nautilus = khống chế; Blitzcrank = kéo
UTILITY Milio: Blitzcrank = kéo; Leona = áp sát
UTILITY Zyra: Blitzcrank = kéo; Leona = áp sát
"#;

/// Python `_COMBO_TABLE` (237), verbatim. "A + B | mechanic | how".
pub const COMBO_TABLE: &str = r#"
Yasuo + Malphite | chuỗi hất tung | Malphite R hất tung cả nhóm, Yasuo R ngay sau đó giữ họ trên không.
Yasuo + Alistar | chuỗi hất tung | Alistar W rồi Q hất tung, Yasuo R nối dài khống chế.
Yasuo + Gragas | hất văng | Gragas E hoặc R hất văng địch, Yasuo R bắt mục tiêu đang bay.
Yasuo + Diana | gom rồi lốc | Diana R kéo gom địch, Yasuo Q3 lốc trúng nhiều người rồi R.
Yasuo + Janna | hất tung | Janna Q lốc hất tung, Yasuo R theo ngay; Janna còn khiên cho Yasuo.
Yasuo + Rakan | hất tung | Rakan W lao vào hất tung, Yasuo R nối cùng lúc.
Yasuo + Nautilus | hất tung | Nautilus R hất tung dọc đường, Yasuo R mục tiêu chính.
Yasuo + MonkeyKing | hất tung diện rộng | Wukong R xoay hất tung nhiều lần, Yasuo R khi nhiều người bay.
Yasuo + Ornn | hất tung | Ornn R húc hất tung cả hàng, Yasuo R nối.
Yasuo + Rell | hất tung | Rell W đè hất tung, Yasuo R ngay sau.
Yasuo + JarvanIV | hất tung | Jarvan E Q hất tung, Yasuo R; Jarvan R nhốt giữ địch.
Yasuo + Zac | hất tung | Zac E bật nhảy hất tung, Yasuo R theo.
Yasuo + Gnar | hất văng | Gnar R đập tường, Yasuo R nối khống chế.
Yone + Malphite | chuỗi hất tung | Malphite R trước, Yone R nối dài thời gian khống chế cả nhóm.
Yone + Rakan | hất tung | Rakan W vào trước, Yone R kéo thêm người.
Yone + Orianna | gom | Orianna R kéo gom, Yone R xuyên cả nhóm.
Yone + Diana | gom | Diana R kéo gom, Yone R xuyên nhiều người.
Orianna + Malphite | lao vào + bóng | Đặt bóng lên Malphite bằng E, Malphite R lao vào thì Orianna R kéo gom.
Orianna + JarvanIV | lao vào + bóng | Bóng trên Jarvan, Jarvan E Q và R nhốt, Orianna R trúng cả lồng.
Orianna + Amumu | trói + bóng | Bóng trên Amumu, Amumu R trói diện rộng, Orianna R.
Orianna + Sejuani | choáng + bóng | Bóng trên Sejuani, Sejuani R choáng, Orianna R gom.
Orianna + Kennen | lao vào + bóng | Bóng trên Kennen, Kennen R vào giữa, Orianna R.
Orianna + Ashe | choáng từ xa | Ashe R choáng mở giao tranh, Orianna R khu vực đó.
Orianna + Hecarim | lao vào + bóng | Bóng trên Hecarim khi R lao vào làm sợ hãi, Orianna R.
Orianna + Rakan | lao vào + bóng | Bóng trên Rakan, Rakan R mị hoặc, Orianna R.
Orianna + MonkeyKing | lao vào + bóng | Bóng trên Wukong, Wukong R xoay, Orianna R.
Orianna + Vi | lao vào + bóng | Bóng trên Vi khi R lao vào, Orianna R cả nhóm phía sau.
MissFortune + Amumu | trói + mưa đạn | Amumu R trói cả nhóm, Miss Fortune R bắn trọn.
MissFortune + Leona | choáng + mưa đạn | Leona R choáng khu vực, Miss Fortune R.
MissFortune + Malphite | hất tung + mưa đạn | Malphite R hất tung, Miss Fortune R vào chỗ đó.
MissFortune + Rell | hất tung + mưa đạn | Rell W hất tung rồi R gom, Miss Fortune R.
MissFortune + Galio | khiêu khích + mưa đạn | Galio E W khiêu khích cả nhóm, Miss Fortune R.
MissFortune + Sejuani | choáng + mưa đạn | Sejuani R choáng diện rộng, Miss Fortune R.
Kennen + Galio | cùng lao vào | Galio R bay vào cùng lúc Kennen R, khiêu khích giữ địch trong bão.
Kennen + Gragas | hất về bão | Gragas R hất địch dồn về phía Kennen R.
Galio + TwistedFate | cùng đi gank | TF R tới đường, Galio R bay theo, hai người khống chế liên tiếp.
Galio + Nocturne | cùng đi gank | Nocturne R tắt tầm nhìn lao vào, Galio R bay theo bảo vệ.
Lulu + Twitch | bảo vệ xạ thủ | Lulu W tăng tốc cho Twitch tàng hình, R hất tung địch lao vào.
Lulu + KogMaw | bảo vệ xạ thủ | Lulu W tốc đánh và khiên cho Kog'Maw, R khi bị lao vào.
Lulu + Jinx | bảo vệ xạ thủ | Lulu giữ Jinx sống tới khi kích hoạt nội tại.
Lulu + Vayne | bảo vệ xạ thủ | Lulu khiên và R, Vayne đánh tay đôi muộn trận rất mạnh.
Janna + Jinx | bảo vệ xạ thủ | Janna đẩy lùi kẻ lao vào, khiên tăng sát thương cho Jinx.
Janna + KogMaw | bảo vệ xạ thủ | Janna đẩy lùi và R hồi máu, Kog'Maw đứng yên xả đòn.
Kalista + Alistar | ném tank | Kalista R ném Alistar vào, Alistar W Q hất tung cả nhóm.
Kalista + Thresh | ném tank | Kalista R ném Thresh vào, Thresh hất và đèn lồng rút ra.
Kalista + Blitzcrank | kéo + ném | Blitz kéo mục tiêu, Kalista R ném Blitz vào đánh tiếp.
Taric + MasterYi | bất tử | Taric R bất tử cho Master Yi xả đòn giữa giao tranh.
Xayah + Rakan | cặp đôi | Rakan lao vào mị hoặc, Xayah E thu lông trói cả nhóm.
Karthus + Amumu | trói + vùng chết | Amumu R trói, Karthus E và R dọn trận.
Rumble + Amumu | trói + thảm lửa | Amumu R trói, Rumble R thảm lửa trúng cả nhóm.
Seraphine + Amumu | trói + mị hoặc | Amumu R trói, Seraphine R mị hoặc nối dài.
Jhin + Morgana | trói nối trói | Morgana Q trói, Jhin W trói tiếp và bắn trọn R.
Jhin + Zyra | trói nối trói | Zyra E trói, Jhin W trói tiếp.
Draven + Leona | ép đường | Leona mở giao tranh cấp 2, Draven dồn sát thương cực lớn.
Draven + Nautilus | ép đường | Nautilus Q kéo, Draven bắt trọn rìu.
Lucian + Braum | cộng dồn choáng | Lucian bắn nhiều phát nhanh cộng dồn nội tại Braum gây choáng.
Lucian + Nami | tăng sức mạnh | Nami E lên Lucian, mỗi phát bắn làm chậm thêm.
Samira + Rell | khống chế + R | Rell khống chế cả nhóm, Samira E vào và R xoay.
Samira + Leona | khống chế + R | Leona R choáng, Samira nối hạng S rồi R.
Kaisa + Nautilus | đánh dấu + lao vào | Nautilus khống chế kích nội tại Kai'Sa, Kai'Sa R lướt tới mục tiêu bị đánh dấu.
Kaisa + Alistar | khống chế + lao vào | Alistar hất tung, Kai'Sa cộng dồn nội tại rồi R vào.
TwistedFate + Nocturne | cùng đi gank | Nocturne R tắt tầm nhìn, TF R tới cùng lúc khoá mục tiêu.
"#;

/// Python `DEFAULT_ROLES` (115): norm key -> roles, most likely first.
pub static DEFAULT_ROLES: LazyLock<HashMap<String, Vec<&'static str>>> = LazyLock::new(|| {
    let mut out = HashMap::new();
    for tok in ROLE_TABLE.split_whitespace() {
        let (n, codes) = tok.split_once(':').expect("_ROLE_TABLE token");
        out.insert(norm(n), codes.chars().map(|c| role_code(c).expect("role code")).collect());
    }
    out
});

/// Python `COUNTERS` (227): (role, norm enemy) -> [(norm counter, why)].
pub static COUNTERS: LazyLock<HashMap<(String, String), Vec<(String, String)>>> = LazyLock::new(|| {
    let mut out = HashMap::new();
    for (role, enemy, picks) in counter_rows() {
        out.insert(
            (role.to_string(), norm(enemy)),
            picks.into_iter().map(|(p, why)| (norm(p.trim()), why.trim().to_string())).collect(),
        );
    }
    out
});

/// Raw rows of `_COUNTER_TABLE`: (role, enemy, [(pick, why)]) with the names as written.
fn counter_rows() -> Vec<(&'static str, &'static str, Vec<(&'static str, &'static str)>)> {
    COUNTER_TABLE
        .trim()
        .lines()
        .map(|line| {
            let (head, rest) = line.split_once(':').expect("_COUNTER_TABLE head");
            let mut hs = head.split_whitespace();
            let (role, enemy) = (hs.next().expect("role"), hs.next().expect("enemy"));
            let picks = rest
                .split(';')
                .map(|p| {
                    let (a, b) = p.split_once('=').expect("_COUNTER_TABLE pick");
                    (a.trim(), b.trim())
                })
                .collect();
            (role, enemy, picks)
        })
        .collect()
}

/// Python `COMBOS` (301): (norm a, norm b, mechanic, how), table order.
pub static COMBOS: LazyLock<Vec<(String, String, String, String)>> = LazyLock::new(|| {
    combo_rows().into_iter().map(|(a, b, m, h)| (norm(a), norm(b), m.to_string(), h.to_string())).collect()
});

fn combo_rows() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    COMBO_TABLE
        .trim()
        .lines()
        .map(|line| {
            let mut it = line.split('|').map(str::trim);
            let (pair, mech, how) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
            let (a, b) = pair.split_once('+').expect("_COMBO_TABLE pair");
            (a.trim(), b.trim(), mech, how)
        })
        .collect()
}

/// Python `_set` (308).
fn set_of(s: &str) -> HashSet<String> {
    s.split_whitespace().map(norm).collect()
}

macro_rules! trait_set {
    ($($(#[$m:meta])* $name:ident = $text:expr;)*) => { $(
        $(#[$m])*
        pub static $name: LazyLock<HashSet<String>> = LazyLock::new(|| set_of($text));
    )* };
}

// Curated trait sets (authoritative over Data Dragon keyword parsing). Python lines 313-345.
trait_set! {
    /// Python `KNOCKUP`.
    KNOCKUP = "Malphite Alistar Gragas Janna Rakan Rell Ornn Nautilus Yone MonkeyKing Vi Zac JarvanIV Kalista Poppy Chogath Sion XinZhao Taliyah Blitzcrank Gnar LeeSin Thresh Nami Ziggs KSante Hecarim Zyra Orianna Yasuo Aurora";
    /// Python `KNOCKUP_USERS`.
    KNOCKUP_USERS = "Yasuo Yone Samira";
    /// Python `ENGAGE`.
    ENGAGE = "Malphite Amumu Leona Nautilus Alistar Rakan Rell Sejuani JarvanIV Zac Gragas Kennen Galio Ornn Vi Hecarim Rammus Maokai Sion Diana MonkeyKing Lissandra Nocturne Skarner Poppy Thresh Blitzcrank Pyke Volibear Shen Sett KSante Annie Seraphine Ashe Varus Lillia Camille";
    /// Python `AOE`.
    AOE = "Orianna MissFortune Kennen Yasuo Yone Seraphine Brand Annie Galio Karthus Samira Fiddlesticks Amumu Diana Gragas Sona Ziggs Hwei Zyra Rumble Neeko Swain Malphite MonkeyKing Cassiopeia Lux AurelionSol Taliyah Sett Lillia Viktor Morgana Vex Mel Kaisa";
    /// Python `PEEL`.
    PEEL = "Lulu Janna Braum Taric Milio Yuumi Karma Soraka Nami Renata Zilean Thresh Sona Seraphine Alistar Bard Rell";
    /// Python `HYPERCARRY`.
    HYPERCARRY = "Jinx Vayne KogMaw Twitch Kaisa Aphelios Zeri Kayle MasterYi Smolder Yunara Xayah Kassadin";
    /// Python `TANK_KILLERS`.
    TANK_KILLERS = "Vayne Fiora Gwen KogMaw Brand Cassiopeia Camille Mordekaiser Lillia Varus Trundle Kaisa Kayle Garen MasterYi Viego Ryze Aatrox Darius Kassadin Azir Zeri Aphelios Vex";
    /// Python `HEALERS`.
    HEALERS = "Aatrox Soraka DrMundo Vladimir Sylas Warwick Swain Briar Yuumi Zac Fiddlesticks Illaoi Nasus Olaf Sona Nami Milio Udyr Volibear Renekton Trundle Yorick Maokai Kayn Gwen Fiora";
    /// Python `BURST`.
    BURST = "Zed Talon Leblanc Syndra Annie Veigar Khazix Rengar Qiyana Fizz Katarina Akali Evelynn Brand Lux Pyke Naafiri Diana Ahri Kassadin Nocturne Elise Viktor Xerath Draven";
    /// Python `DISENGAGE`.
    DISENGAGE = "Janna Lulu Anivia Poppy Gragas Braum Thresh Alistar Taric Renata Milio Zilean Morgana Trundle Vayne Gnar Azir";
    /// Python `DIVE`.
    DIVE = "Hecarim Vi JarvanIV Camille Irelia Diana Kayn Rengar Khazix Nocturne MonkeyKing Zac Malphite Yone Yasuo Ekko Akali Zed Talon Leblanc Fizz Katarina Qiyana Elise Rammus Volibear Kled Riven XinZhao LeeSin Pantheon Briar Nilah Samira Rell Leona Nautilus Amumu Sejuani";
    /// Python `POKE`.
    POKE = "Xerath Velkoz Ziggs Jayce Varus Ezreal Lux Zoe Hwei Corki Caitlyn Jhin Nidalee Karma Mel Brand Viktor Kennen Teemo Quinn";
    /// Python `TANKS`.
    TANKS = "Malphite Rammus Ornn KSante Leona Nautilus Alistar Braum Maokai Sejuani Sion TahmKench Amumu Zac Chogath Poppy Shen Galio Rell Taric Skarner Nunu Thresh DrMundo Volibear Sett Gragas Garen JarvanIV Udyr Singed";
    /// Python `AD_OVERRIDE`.
    AD_OVERRIDE = "Kaisa Corki Shyvana Ezreal Varus Kayn";
    /// Python `AP_OVERRIDE`.
    AP_OVERRIDE = "Katarina Kayle Akali Diana Ekko Evelynn Fizz Kassadin Elise Nidalee Gwen Mordekaiser Sylas Lillia Amumu Fiddlesticks Rumble Kennen Teemo Singed Gragas Malphite Sejuani Zac Maokai Nunu Galio Ornn";
}

/// Python `META_TIERS_DEFAULT["tiers"]` (349): (tier, champion, role), in Python's order.
pub const META_TIERS_DEFAULT: &[(&str, &str, &str)] = &[
    ("S+", "Ahri", "MIDDLE"),
    ("S+", "Lux", "UTILITY"),
    ("S+", "Kai'Sa", "BOTTOM"),
    ("S+", "Lee Sin", "JUNGLE"),
    ("S+", "Sett", "TOP"),
    ("S", "Malphite", "TOP"),
    ("S", "Lulu", "UTILITY"),
    ("S", "Jarvan IV", "JUNGLE"),
    ("S", "Jinx", "BOTTOM"),
    ("S", "Zed", "MIDDLE"),
    ("A", "Alistar", "UTILITY"),
    ("A", "Nasus", "TOP"),
    ("A", "Amumu", "JUNGLE"),
    ("A", "LeBlanc", "MIDDLE"),
    ("A", "Tristana", "BOTTOM"),
    ("B", "Jayce", "JUNGLE"),
    ("B", "Tahm Kench", "TOP"),
    ("B", "Vayne", "BOTTOM"),
    ("B", "Annie", "MIDDLE"),
    ("B", "Bard", "UTILITY"),
    ("C", "Skarner", "JUNGLE"),
    ("C", "Taric", "UTILITY"),
    ("C", "Pantheon", "MIDDLE"),
    ("C", "Quinn", "TOP"),
    ("C", "Veigar", "BOTTOM"),
    ("D", "Shen", "JUNGLE"),
    ("D", "Katarina", "BOTTOM"),
    ("D", "Fiddlesticks", "UTILITY"),
    ("D", "Riven", "MIDDLE"),
    ("D", "Anivia", "TOP"),
];
/// Python `META_TIERS_DEFAULT["source"]`.
pub const META_TIERS_SOURCE: &str = "metasrc.com (do chủ sở hữu cung cấp)";

/// Python `TIER_BONUS` (366), in order S+ .. D.
pub const TIER_BONUS: &[(&str, f64)] = &[("S+", 0.6), ("S", 0.5), ("A", 0.35), ("B", 0.2), ("C", 0.1), ("D", 0.0)];

/// Python `TIER_BONUS.get(tier)`; `None` for an unknown tier.
pub fn tier_bonus(tier: &str) -> Option<f64> {
    TIER_BONUS.iter().find(|(t, _)| *t == tier).map(|(_, b)| *b)
}

/// Python `load_meta_tiers()` result: `{"patch", "source", "table": {(key, role): tier}}`.
/// `table` keeps Python's dict insertion order (`ban_hints` iterates it).
#[derive(Debug, Clone, Default)]
pub struct MetaTiers {
    pub patch: String,
    pub source: String,
    rows: Vec<((String, String), String)>,
    index: HashMap<(String, String), usize>,
}

impl MetaTiers {
    /// Python dict assignment: a repeated key keeps its first position, takes the new value.
    pub fn insert(&mut self, key: String, role: String, tier: String) {
        let k = (key, role);
        if let Some(&i) = self.index.get(&k) {
            self.rows[i].1 = tier;
        } else {
            self.index.insert(k.clone(), self.rows.len());
            self.rows.push((k, tier));
        }
    }
    pub fn get(&self, key: &str, role: &str) -> Option<&str> {
        self.index.get(&(key.to_string(), role.to_string())).map(|&i| self.rows[i].1.as_str())
    }
    /// ((norm key, role), tier) in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&(String, String), &str)> {
        self.rows.iter().map(|(k, t)| (k, t.as_str()))
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// Test helper: tiers built from (champion, role, tier) rows.
    pub fn from_rows(patch: &str, rows: &[(&str, &str, &str)]) -> MetaTiers {
        let mut t = MetaTiers { patch: patch.to_string(), ..Default::default() };
        for (c, r, tier) in rows {
            t.insert(norm(c), r.to_string(), tier.to_string());
        }
        t
    }
}

/// Python `str(x)` for a JSON scalar.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

/// Python `load_meta_tiers(path)` (369): embedded defaults, replaced (not merged) by
/// `~/lol_coach_logs/draft/meta_tiers.json` when it is a dict with a "tiers" list.
pub fn load_meta_tiers(path: Option<&Path>) -> MetaTiers {
    let p = path.map(Path::to_path_buf).unwrap_or_else(|| draft_dir().join("meta_tiers.json"));
    let loaded = std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v.get("tiers").is_some_and(Value::is_array));
    let mut out = MetaTiers::default();
    match loaded {
        Some(data) => {
            for row in data["tiers"].as_array().into_iter().flatten() {
                // row["tier"], row["champion"], row["role"]: KeyError/TypeError -> skip
                let (Some(t), Some(c), Some(r)) = (row.get("tier"), row.get("champion"), row.get("role")) else { continue };
                let Some(c) = c.as_str() else { continue }; // norm(non-str) raises TypeError
                let t = py_str(t).to_uppercase();
                if tier_bonus(&t).is_some() {
                    out.insert(norm(c), py_str(r).to_uppercase(), t);
                }
            }
            out.patch = data.get("patch").map(py_str).unwrap_or_else(|| META_PATCH.to_string());
            out.source = data.get("source").map(py_str).unwrap_or_default();
        }
        None => {
            for (t, c, r) in META_TIERS_DEFAULT {
                out.insert(norm(c), r.to_string(), t.to_string());
            }
            out.patch = META_PATCH.to_string();
            out.source = META_TIERS_SOURCE.to_string();
        }
    }
    out
}

/// Python `load_matchups()` result: `{"source", "table": {(ROLE, enemy, cand): (winrate 0-1, games)}}`.
#[derive(Debug, Clone, Default)]
pub struct Matchups {
    pub source: String,
    pub table: HashMap<(String, String, String), (f64, i64)>,
}

/// Python `float(x)` for JSON.
fn py_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Python `int(x)` for JSON (floats truncate, numeric strings parse).
pub(crate) fn py_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

/// Python `load_matchups(path)` (390): the owner's optional `matchups.json` (never fetched).
/// winrate 0-100 is scaled to 0-1; rows under `min_games` (default 200) are dropped.
pub fn load_matchups(path: Option<&Path>) -> Matchups {
    let p = path.map(Path::to_path_buf).unwrap_or_else(|| draft_dir().join("matchups.json"));
    let Some(data) = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Matchups::default();
    };
    let Some(obj) = data.as_object() else { return Matchups::default() };
    let min_games = obj.get("min_games").and_then(py_int).unwrap_or(200);
    let mut out = HashMap::new();
    if let Some(roles) = obj.get("matchups").and_then(Value::as_object) {
        for (role, enemies) in roles {
            for (enemy, mine) in enemies.as_object().into_iter().flatten() {
                for (cand, row) in mine.as_object().into_iter().flatten() {
                    let Some(mut wr) = row.get("winrate").and_then(py_float) else { continue };
                    let games = match row.get("games") {
                        None => 0,
                        Some(g) => match py_int(g) {
                            Some(g) => g,
                            None => continue,
                        },
                    };
                    if wr > 1.0 {
                        wr /= 100.0;
                    }
                    if games >= min_games {
                        out.insert((role.to_uppercase(), norm(enemy), norm(cand)), (wr, games));
                    }
                }
            }
        }
    }
    Matchups { source: obj.get("source").map(py_str).unwrap_or_default(), table: out }
}

/// Leading `(\d+)\.(\d+)` (Python `re.match`).
fn major_minor(s: &str) -> Option<(i64, i64)> {
    let a = s.bytes().take_while(u8::is_ascii_digit).count();
    let rest = s[a..].strip_prefix('.')?;
    let b = rest.bytes().take_while(u8::is_ascii_digit).count();
    if a == 0 || b == 0 {
        return None;
    }
    Some((s[..a].parse().ok()?, rest[..b].parse().ok()?))
}

/// Python `patch_note(game_version, meta_patch)` (413): warning when the game's patch differs
/// from the tier list's major.minor. The client reports 16.23.x for patch 26.23 (16 -> 26).
pub fn patch_note(game_version: Option<&str>, meta_patch: &str) -> Option<String> {
    let gv = game_version.filter(|g| !g.is_empty())?;
    let (mut major, minor) = major_minor(gv)?;
    let mp = major_minor(meta_patch)?;
    if major < 20 {
        major += 10;
    }
    if (major, minor) != mp {
        return Some(format!(
            "Lưu ý: bảng tier là của bản {meta_patch}, game đang ở bản {major}.{minor} ({gv}); tier có thể đã lỗi thời."
        ));
    }
    None
}

/// The tables `lc-knowledge` indexes (Python draft_search read them from draft_coach.py with
/// `ast`). Names are passed as written in the tables (the knowledge crate resolves them).
/// `counters` rows are `(role, enemy, pick, note)`, one per `Pick = note` entry, table order.
pub fn static_tables() -> lc_knowledge::StaticTables {
    let mut t = lc_knowledge::StaticTables::default();
    for (role, enemy, picks) in counter_rows() {
        for (pick, why) in picks {
            t.counters.push((role.to_string(), enemy.to_string(), pick.to_string(), why.to_string()));
        }
    }
    t.combos = combo_rows().into_iter().map(|(a, b, m, h)| (a.into(), b.into(), m.into(), h.into())).collect();
    t.roles = ROLE_TABLE
        .split_whitespace()
        .filter_map(|tok| tok.split_once(':'))
        .map(|(n, codes)| (n.to_string(), vec![codes.to_string()]))
        .collect();
    t.tiers = META_TIERS_DEFAULT.iter().map(|(tier, c, r)| (c.to_string(), r.to_string(), tier.to_string())).collect();
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_parse_like_python() {
        assert_eq!(DEFAULT_ROLES["monkeyking"], vec!["JUNGLE", "TOP"]);
        assert_eq!(DEFAULT_ROLES["brand"], vec!["UTILITY", "MIDDLE", "JUNGLE"]);
        assert_eq!(COUNTERS[&("MIDDLE".to_string(), "zed".to_string())][0].0, "lissandra");
        assert_eq!(COMBOS[0].0, "yasuo");
        assert_eq!(COMBOS[0].1, "malphite");
        assert!(KNOCKUP.contains("monkeyking") && TANKS.contains("ksante"));
        assert_eq!(META_TIERS_DEFAULT.len(), 30);
        let st = static_tables();
        assert_eq!(st.counters[0], ("TOP".into(), "Darius".into(), "Vayne".into(), "thả diều tầm xa, Darius khó áp sát để cộng dồn".into()));
        assert_eq!(st.roles[0], ("Aatrox".into(), vec!["T".into()]));
        assert_eq!(st.combos.len(), COMBOS.len());
    }
}
