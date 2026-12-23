//! Detección local del idioma de un texto. No hace llamadas de red.
//!
//! Usa whichlang (menos de 1 MB, 16 idiomas) más reglas por escritura para los idiomas de `Lang`
//! que whichlang no conoce. Se descartó lingua: acierta parecido en frases cortas, pero sus modelos
//! suman 79 MB al ejecutable (decisión 0006).

use crate::Lang;

/// Pares (simplificado, tradicional) de caracteres frecuentes cuya forma difiere entre escrituras.
/// Se evitan los pares donde la forma simplificada también se usa en tradicional (干, 后, 里, 面).
const SCRIPT_PAIRS: &str = "们們 这這 为為 国國 说說 时時 来來 会會 对對 机機 开開 发發 学學 门門 长長 \
    东東 车車 见見 话話 书書 万萬 与與 个個 么麼 还還 进進 过過 种種 点點 现現 经經 业業 无無 问問 \
    动動 实實 应應 体體 头頭 区區 电電 网網 数數 请請 谢謝 吗嗎 没沒 读讀 语語 儿兒 爱愛 钱錢 马馬 \
    气氣 买買 卖賣 让讓 认認 记記 讲講 论論 总總 热熱 样樣 观觀 听聽 场場 题題 报報 难難 关關 间間 \
    乐樂 华華 红紅 绿綠 蓝藍 画畫 单單 导導 师師 带帶 帮幫 广廣 历歷 将將 张張 当當 战戰 术術 极極 \
    条條 构構 标標 欢歡 欧歐 汉漢 湾灣 灯燈 鸟鳥 鱼魚 龙龍 兴興 写寫 济濟 约約 级級 组組 结結 \
    给給 统統 线線 软軟 设設 计計 订訂 误誤 该該 详詳 调調 选選 达達 运運 边邊 远遠 适適 递遞 离離 \
    须須 顾顧 页頁 项項 预預 颜顏 风風 饭飯 馆館 驾駕 验驗 鲜鮮 麦麥 齐齊";

/// Idioma más probable de `text`, o `None` si no hay suficiente certeza.
///
/// whichlang siempre elige un idioma, incluso para "Hola" (que da italiano) o para texto en
/// griego. Por eso no se adivina en alfabeto latino con menos de dos palabras o diez letras, ni con
/// escrituras que `Lang` no cubre. La detección orienta: quien traduce puede corregirla.
/// Límites conocidos: el indonesio sale como otro idioma, el ucraniano sin і/ї/є/ґ sale como ruso
/// y el japonés escrito solo con kanji sale como chino.
pub fn detect(text: &str) -> Option<Lang> {
    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() {
        return None;
    }
    let unsupported = letters.iter().filter(|c| !is_supported_script(**c)).count();
    if unsupported * 5 > letters.len() {
        return None;
    }
    if let Some(lang) = by_script(&letters) {
        return Some(lang);
    }
    let latin = letters.iter().all(|c| is_latin(*c));
    if latin && (letters.len() < 10 || text.split_whitespace().count() < 2) {
        return None;
    }
    let detected = whichlang::detect_language(text);
    // whichlang no conoce el polaco: con letras polacas y sin un idioma romance o el inglés claro,
    // es polaco. Así "El museo de Łódź abrió" sigue siendo español.
    if has_polish_letters(&letters)
        && !matches!(
            detected,
            whichlang::Lang::Spa
                | whichlang::Lang::Eng
                | whichlang::Lang::Fra
                | whichlang::Lang::Ita
                | whichlang::Lang::Por
        )
    {
        return Some(Lang::Polish);
    }
    Some(match detected {
        whichlang::Lang::Ara => Lang::Arabic,
        whichlang::Lang::Cmn => chinese_script(text),
        whichlang::Lang::Deu => Lang::German,
        whichlang::Lang::Eng => Lang::English,
        whichlang::Lang::Fra => Lang::French,
        whichlang::Lang::Hin => Lang::Hindi,
        whichlang::Lang::Ita => Lang::Italian,
        whichlang::Lang::Jpn => Lang::Japanese,
        whichlang::Lang::Kor => Lang::Korean,
        whichlang::Lang::Nld => Lang::Dutch,
        whichlang::Lang::Por => Lang::Portuguese,
        whichlang::Lang::Rus => Lang::Russian,
        whichlang::Lang::Spa => Lang::Spanish,
        whichlang::Lang::Tur => Lang::Turkish,
        whichlang::Lang::Vie => Lang::Vietnamese,
        // El sueco no está en `Lang`.
        whichlang::Lang::Swe => return None,
    })
}

/// Latín básico y extendido, incluido el vietnamita (U+1E00–U+1EFF).
fn is_latin(c: char) -> bool {
    (c as u32) < 0x0250 || ('\u{1E00}'..='\u{1EFF}').contains(&c)
}

/// Escrituras de los idiomas de `Lang`. Griego, hebreo, armenio y otras quedan fuera.
fn is_supported_script(c: char) -> bool {
    let code = c as u32;
    is_latin(c)
        || matches!(code,
            0x0400..=0x04FF                                   // cirílico
            | 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF               // árabe
            | 0x0900..=0x097F                                 // devanagari (hindi)
            | 0x0E00..=0x0E7F                                 // tailandés
            | 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF // hangul
            | 0x3040..=0x30FF | 0x31F0..=0x31FF               // kana
            | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
            | 0x20000..=0x2FFFF                               // ideogramas
            | 0xFF00..=0xFFEF) // formas de ancho completo
}

/// Idiomas que whichlang no conoce pero se reconocen por sus letras: el tailandés por su alfabeto
/// y el ucraniano por las letras cirílicas que el ruso no usa.
fn by_script(letters: &[char]) -> Option<Lang> {
    let thai = letters
        .iter()
        .filter(|c| ('\u{0E00}'..='\u{0E7F}').contains(*c))
        .count();
    if thai * 2 > letters.len() {
        return Some(Lang::Thai);
    }
    let cyrillic = letters
        .iter()
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(c));
    if cyrillic && letters.iter().any(|c| "іїєґІЇЄҐ".contains(*c)) {
        return Some(Lang::Ukrainian);
    }
    None
}

fn has_polish_letters(letters: &[char]) -> bool {
    letters.iter().any(|c| "łąęśźżćńŁĄĘŚŹŻĆŃ".contains(*c))
}

/// whichlang trata el chino como un solo idioma. Se decide la escritura contando caracteres
/// que solo existen en una de las dos; si hay empate (o ninguno), gana simplificado,
/// que es la escritura más usada.
fn chinese_script(text: &str) -> Lang {
    let (mut simplified, mut traditional) = (0_usize, 0_usize);
    for pair in SCRIPT_PAIRS.split_whitespace() {
        let mut chars = pair.chars();
        let (Some(simple), Some(trad)) = (chars.next(), chars.next()) else {
            continue;
        };
        simplified += text.chars().filter(|&c| c == simple).count();
        traditional += text.chars().filter(|&c| c == trad).count();
    }
    if traditional > simplified {
        Lang::ChineseTraditional
    } else {
        Lang::ChineseSimplified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_none() {
        assert_eq!(detect(""), None);
        assert_eq!(detect("   \n\t"), None);
    }

    #[test]
    fn too_short_or_non_linguistic_text_is_none() {
        for text in [
            "ok",
            "12345",
            "...",
            "a1",
            "año",
            "Hola",
            "Hola mundo",
            "Danke",
        ] {
            assert_eq!(detect(text), None, "texto: {text}");
        }
    }

    #[test]
    fn detects_short_phrases() {
        let cases = [
            ("¿Dónde está la biblioteca?", Lang::Spanish),
            ("Where is the station", Lang::English),
            ("Obrigado pela ajuda", Lang::Portuguese),
            ("Où se trouve la gare", Lang::French),
            ("Wo ist der Bahnhof", Lang::German),
            ("駅はどこですか", Lang::Japanese),
            ("你好，今天天气很好", Lang::ChineseSimplified),
            ("你好，今天天氣很好", Lang::ChineseTraditional),
            ("Где находится вокзал", Lang::Russian),
        ];
        for (text, expected) in cases {
            assert_eq!(detect(text), Some(expected), "texto: {text}");
        }
    }

    #[test]
    fn detects_long_paragraphs() {
        let cases = [
            (
                "La traducción automática ha avanzado mucho en los últimos años, y hoy es posible \
                 leer páginas enteras en otro idioma sin salir de la aplicación.",
                Lang::Spanish,
            ),
            (
                "Machine translation has improved a lot in recent years, and today it is possible \
                 to read whole pages in another language without leaving the application.",
                Lang::English,
            ),
            (
                "A tradução automática avançou muito nos últimos anos, e hoje é possível ler \
                 páginas inteiras em outro idioma sem sair do aplicativo.",
                Lang::Portuguese,
            ),
            (
                "La traduction automatique a beaucoup progressé ces dernières années, et il est \
                 désormais possible de lire des pages entières dans une autre langue.",
                Lang::French,
            ),
            (
                "Die maschinelle Übersetzung hat in den letzten Jahren große Fortschritte gemacht, \
                 und heute kann man ganze Seiten in einer anderen Sprache lesen.",
                Lang::German,
            ),
            (
                "機械翻訳はここ数年で大きく進歩し、今ではアプリを離れることなく、他の言語の\
                 ページ全体を読むことができます。",
                Lang::Japanese,
            ),
            (
                "机器翻译在最近几年取得了很大进步，现在可以在不离开应用程序的情况下阅读\
                 其他语言的整个网页。",
                Lang::ChineseSimplified,
            ),
            (
                "機器翻譯在最近幾年取得了很大進步，現在可以在不離開應用程式的情況下閱讀\
                 其他語言的整個網頁。",
                Lang::ChineseTraditional,
            ),
            (
                "Машинный перевод за последние годы сильно продвинулся вперёд, и сегодня можно \
                 читать целые страницы на другом языке, не выходя из приложения.",
                Lang::Russian,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(detect(text), Some(expected), "texto: {text}");
        }
    }

    #[test]
    fn detects_languages_whichlang_does_not_know() {
        let cases = [
            ("สวัสดีครับ", Lang::Thai),
            ("Привіт, як справи?", Lang::Ukrainian),
            ("Dziękuję bardzo za pomoc", Lang::Polish),
        ];
        for (text, expected) in cases {
            assert_eq!(detect(text), Some(expected), "texto: {text}");
        }
    }

    #[test]
    fn unsupported_scripts_are_none() {
        for text in [
            "Ευχαριστώ πολύ φίλε μου",
            "תודה רבה לך חבר",
            "মেনি থ্যাংকস বন্ধু",
        ] {
            assert_eq!(detect(text), None, "texto: {text}");
        }
    }

    #[test]
    fn polish_place_names_do_not_change_the_language() {
        assert_eq!(
            detect("El museo de Łódź abrió una nueva sala este año"),
            Some(Lang::Spanish)
        );
        assert_eq!(
            detect("The Łódź museum opened a new wing this year"),
            Some(Lang::English)
        );
    }

    #[test]
    fn chinese_without_marker_characters_defaults_to_simplified() {
        assert_eq!(chinese_script("你好"), Lang::ChineseSimplified);
    }

    #[test]
    fn script_pairs_are_well_formed() {
        for pair in SCRIPT_PAIRS.split_whitespace() {
            let chars: Vec<char> = pair.chars().collect();
            assert_eq!(chars.len(), 2, "par mal formado: {pair}");
            assert_ne!(chars[0], chars[1], "par sin diferencia: {pair}");
        }
    }
}
