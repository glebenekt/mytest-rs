use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Read;

use encoding_rs::WINDOWS_1251;
use serde::Serialize;
use thiserror::Error;

const QUESTION_TYPES: [&str; 9] = [
    "single_choice",
    "multiple_choice",
    "ordering",
    "matching",
    "true_false",
    "numeric_input",
    "text_input",
    "hotspot",
    "word_scramble",
];

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("файл слишком короткий")]
    TooShort,
    #[error("неверная сигнатура после расшифровки")]
    BadSignature,
    #[error("некорректная длина строки: {0}")]
    BadLength(u32),
    #[error("выход за пределы потока")]
    Eof,
    #[error("ошибка распаковки zlib: {0}")]
    Zlib(String),
    #[error("не найден блок вопросов в распакованном потоке")]
    NoQuestions,
    #[error("некорректное количество вариантов: {0}")]
    BadOptionCount(i32),
    #[error("некорректное количество ответов: {0}")]
    BadAnswerCount(i32),
    #[error("формат MyTestXPro (защищённый файл) не поддерживается")]
    UnsupportedPro,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionItem {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_correct: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correct_position: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pair {
    pub left: String,
    pub right: Option<String>,
    pub match_index: i32,
}

pub type HotspotRegions = Vec<Vec<[u32; 2]>>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NumericAnswer {
    pub value: f64,
    pub tolerance: f64,
    pub extra: f64,
    pub flag: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NumericRange {
    pub from: f64,
    pub to: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Question {
    pub type_id: u8,
    #[serde(rename = "type")]
    pub kind: String,
    pub topic_id: u32,
    pub topic: String,
    pub points: u32,
    pub question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_index: Option<u32>,
    #[serde(skip_serializing_if = "is_false")]
    pub has_picture: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<OptionItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairs: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_answer: Option<NumericAnswer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_ranges: Option<Vec<NumericRange>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_number_order: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_answers: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_sensitive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_as_regexp: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotspot_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotspot_regions: Option<HotspotRegions>,
    pub number: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestResult {
    pub format: &'static str,
    pub version: String,
    pub questions_count: usize,
    pub questions: Vec<Question>,
}

fn decode_cp1251(bytes: &[u8]) -> String {
    let (cow, _, _) = WINDOWS_1251.decode(bytes);
    cow.into_owned()
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn contains_pict(raw_rtf: &[u8]) -> bool {
    raw_rtf.windows(5).any(|w| w == b"\\pict")
}

/// Расшифровка потока MyTestX (поточный XOR со state-машиной).
pub fn decrypt_mtf(data: &[u8]) -> Vec<u8> {
    decrypt_mtf_with(data, 0x00A9, 0x001C, 0x0001)
}

pub fn decrypt_mtf_with(data: &[u8], k0: u16, k1: u16, state: u16) -> Vec<u8> {
    let mut state = state;
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        let s_low = (state & 0xFF) as u8;
        let dec = b ^ s_low;
        out.push(dec);
        let sum = dec.wrapping_add(s_low) as u16;
        state = (sum & 0xFF).wrapping_mul(k0).wrapping_add(k1);
    }
    out
}

fn is_guid(s: &str) -> bool {
    s.len() == 38
        && s.starts_with('{')
        && s.ends_with('}')
        && s[1..37]
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn remove_rtf_groups(text: &str) -> String {
    const KEYWORDS: [&str; 6] = [
        "fonttbl",
        "colortbl",
        "stylesheet",
        "info",
        "generator",
        "pict",
    ];
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
            let mut j = i + 2;
            let qualifies = if j < bytes.len() && bytes[j] == b'*' {
                // {\*\...} — игнорируемая служебная группа
                j + 1 < bytes.len() && bytes[j + 1] == b'\\'
            } else {
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                    j += 1;
                }
                let word = &text[start..j];
                KEYWORDS.iter().any(|kw| word.starts_with(kw))
            };
            if qualifies {
                // Удаляем группу целиком по балансу скобок (включая вложенные группы)
                let mut depth = 0usize;
                let mut k = i;
                let mut end = None;
                while k < bytes.len() {
                    match bytes[k] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = Some(k);
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                if let Some(end) = end {
                    i = end + 1;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn replace_hex_escapes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\'
            && i + 3 < chars.len()
            && chars[i + 1] == '\''
            && chars[i + 2].is_ascii_hexdigit()
            && chars[i + 3].is_ascii_hexdigit()
        {
            let hi = chars[i + 2].to_digit(16).unwrap() as u8;
            let lo = chars[i + 3].to_digit(16).unwrap() as u8;
            out.push_str(&decode_cp1251(&[(hi << 4) | lo]));
            i += 4;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn replace_control_sequence(text: &str, names: &[&str], replacement: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let rest = &text[i + 1..];
            let mut matched = None;
            for name in names {
                if let Some(after) = rest.strip_prefix(name) {
                    let boundary = match after.chars().next() {
                        None => true,
                        Some(c) => !(c.is_alphanumeric() || c == '_'),
                    };
                    if boundary {
                        matched = Some((name.len(), after));
                        break;
                    }
                }
            }
            if let Some((nlen, after)) = matched {
                out.push_str(replacement);
                let mut consumed = 1 + nlen;
                for c in after.chars() {
                    if c.is_whitespace() {
                        consumed += c.len_utf8();
                    } else {
                        break;
                    }
                }
                i += consumed;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_control_words(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'-' {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            // \s? — максимум один пробельный символ
            if j < bytes.len() {
                let ch = text[j..].chars().next().unwrap();
                if ch.is_whitespace() {
                    j += ch.len_utf8();
                }
            }
            i = j;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_times_prefix(s: &str) -> String {
    let mut cur = s;
    loop {
        if let Some(rest) = cur.strip_prefix("Times New Roman") {
            let mut r = rest;
            let trimmed = r.trim_start_matches(|c: char| c.is_whitespace());
            let had_ws = trimmed.len() != r.len();
            if had_ws && trimmed.starts_with("CYR") {
                r = &trimmed[3..];
            }
            if let Some(r2) = r.strip_prefix(';') {
                cur = r2.trim_start_matches(|c: char| c.is_whitespace());
                continue;
            }
        }
        break;
    }
    cur.to_string()
}

/// Достаёт чистый текст из RTF-блока MyTestX (cp1251).
pub fn clean_rtf(rtf_bytes: &[u8]) -> String {
    if rtf_bytes.is_empty() {
        return String::new();
    }
    let text = decode_cp1251(rtf_bytes);
    clean_rtf_text(&text)
}

fn clean_rtf_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut text = text.to_string();
    if !text.trim_start().starts_with("{\\rtf") {
        return text.trim().to_string();
    }

    text = replace_hex_escapes(&text);
    for _ in 0..4 {
        let next = remove_rtf_groups(&text);
        if next == text {
            break;
        }
        text = next;
    }

    text = replace_control_sequence(&text, &["par", "line"], "\n");
    text = replace_control_sequence(&text, &["tab"], "\t");
    text = strip_control_words(&text);
    text = text.replace(['{', '}'], "");
    let cleaned = text
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    strip_times_prefix(&cleaned).trim().to_string()
}

#[derive(Clone, Copy)]
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], ParseError> {
        let end = self.pos.checked_add(n).ok_or(ParseError::Eof)?;
        if end > self.data.len() {
            return Err(ParseError::Eof);
        }
        let res = &self.data[self.pos..end];
        self.pos = end;
        Ok(res)
    }

    fn read_u8(&mut self) -> Result<u8, ParseError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_i32(&mut self) -> Result<i32, ParseError> {
        Ok(i32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }

    fn read_u32(&mut self) -> Result<u32, ParseError> {
        Ok(u32::from_le_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }

    fn read_f64(&mut self) -> Result<f64, ParseError> {
        Ok(f64::from_le_bytes(self.read_bytes(8)?.try_into().unwrap()))
    }

    fn read_str(&mut self) -> Result<Vec<u8>, ParseError> {
        let length = self.read_u32()?;
        if length > 50_000_000 {
            return Err(ParseError::BadLength(length));
        }
        Ok(self.read_bytes(length as usize)?.to_vec())
    }

    /// Строка формата MyTestX 10.x: u32 — длина в UTF-16 code units.
    fn read_utf16_str(&mut self) -> Result<String, ParseError> {
        let length = self.read_u32()?;
        if length > 25_000_000 {
            return Err(ParseError::BadLength(length));
        }
        let bytes = self.read_bytes(length as usize * 2)?;
        Ok(decode_utf16le(bytes))
    }
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    String::from_utf16_lossy(&units)
}

fn extract_v3_topics(header: &[u8]) -> Option<HashMap<u32, String>> {
    let guid_offset = header.windows(4 + 38).position(|bytes| {
        bytes[..4] == 38u32.to_le_bytes() && is_guid(&decode_cp1251(&bytes[4..]))
    })?;
    let mut reader = Reader::new(header, guid_offset + 4 + 38);
    let count = reader.read_u32().ok()? as usize;
    let mut topics = HashMap::new();
    // FUN_004dcdd4 reads each topic as ID, name, description, question count and a flag.
    for _ in 0..count {
        let id = reader.read_u32().ok()?;
        let name = reader.read_str().ok()?;
        let _description = reader.read_str().ok()?;
        let _questions_to_select = reader.read_u32().ok()?;
        let _select_questions = reader.read_u8().ok()?;
        topics.insert(id, decode_cp1251(&name).trim().to_owned());
    }
    Some(topics)
}

fn parse_question(reader: &mut Reader, topics: &HashMap<u32, String>, number: usize) -> Result<Question, ParseError> {
    let type_id = reader.read_u8()?;
    let raw_question = reader.read_str()?;
    let has_picture = contains_pict(&raw_question);
    let question = clean_rtf(&raw_question);
    let hint_text = clean_rtf(&reader.read_str()?);
    let points = reader.read_u32()?;
    let _time_limit = reader.read_u32()?;
    let _extra_str = clean_rtf(&reader.read_str()?);
    let _extra_value = reader.read_u32()?;
    let _meta_str = clean_rtf(&reader.read_str()?);
    let topic_id = reader.read_u32()?;

    let kind = QUESTION_TYPES
        .get(type_id.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("unknown")
        .to_string();
    let kind = if (1..=QUESTION_TYPES.len() as u8).contains(&type_id) {
        kind
    } else {
        format!("unknown_{type_id}")
    };
    let topic = topics
        .get(&topic_id)
        .cloned()
        .unwrap_or_else(|| format!("Тема #{topic_id}"));

    let mut q_obj = Question {
        type_id,
        kind,
        topic_id,
        topic,
        points,
        question,
        hint: if hint_text.is_empty() { None } else { Some(hint_text) },
        image_index: None,
        has_picture,
        options: None,
        pairs: None,
        numeric_answer: None,
        numeric_ranges: None,
        check_number_order: None,
        text_answer: None,
        text_answers: None,
        case_sensitive: None,
        check_as_regexp: None,
        hotspot_hex: None,
        hotspot_regions: None,
        number,
    };

    if (1..=5).contains(&type_id) {
        let opt_count = reader.read_i32()?;
        if !(0..=10_000).contains(&opt_count) {
            return Err(ParseError::BadOptionCount(opt_count));
        }
        let mut options_raw = Vec::with_capacity(opt_count as usize);
        for _ in 0..opt_count {
            options_raw.push(clean_rtf(&reader.read_str()?));
        }

        let ans_count = reader.read_i32()?;
        if !(0..=10_000).contains(&ans_count) {
            return Err(ParseError::BadAnswerCount(ans_count));
        }
        let mut answers_vals = Vec::with_capacity(ans_count as usize);
        for _ in 0..ans_count {
            answers_vals.push(reader.read_i32()?);
        }

        if type_id == 4 {
            let right_count = reader.read_i32()?;
            if !(0..=10_000).contains(&right_count) {
                return Err(ParseError::BadOptionCount(right_count));
            }
            let mut right_items = Vec::with_capacity(right_count as usize);
            for _ in 0..right_count {
                right_items.push(clean_rtf(&reader.read_str()?));
            }
            let mut pairs = Vec::new();
            for (idx, left_txt) in options_raw.into_iter().enumerate() {
                // Пустые слоты (формат всегда резервирует 10 позиций) пропускаем
                if left_txt.is_empty() {
                    continue;
                }
                let target_idx = answers_vals.get(idx).copied().unwrap_or(0);
                let right_txt = if target_idx >= 1 && (target_idx as usize) <= right_items.len() {
                    Some(right_items[(target_idx - 1) as usize].clone())
                } else {
                    None
                };
                pairs.push(Pair {
                    left: left_txt,
                    right: right_txt,
                    match_index: target_idx,
                });
            }
            q_obj.pairs = Some(pairs);
        } else if type_id == 3 {
            let mut options = Vec::new();
            for (idx, opt_txt) in options_raw.into_iter().enumerate() {
                if opt_txt.is_empty() {
                    continue;
                }
                options.push(OptionItem {
                    text: opt_txt,
                    is_correct: None,
                    correct_position: answers_vals.get(idx).copied(),
                });
            }
            q_obj.options = Some(options);
        } else {
            let mut options = Vec::new();
            for (idx, opt_txt) in options_raw.into_iter().enumerate() {
                if opt_txt.is_empty() {
                    continue;
                }
                let val = answers_vals.get(idx).copied().unwrap_or(0);
                options.push(OptionItem {
                    text: opt_txt,
                    is_correct: Some(val == 1),
                    correct_position: None,
                });
            }
            q_obj.options = Some(options);
        }
    } else if type_id == 6 {
        let val1 = reader.read_f64()?;
        let val2 = reader.read_f64()?;
        let val3 = reader.read_f64()?;
        let flag6 = reader.read_u8()?;
        q_obj.numeric_answer = Some(NumericAnswer {
            value: val1,
            tolerance: val2,
            extra: val3,
            flag: flag6,
        });
    } else if type_id == 7 {
        let ans_text = clean_rtf(&reader.read_str()?);
        let case_sensitive = reader.read_u8()?;
        q_obj.text_answer = Some(ans_text);
        q_obj.case_sensitive = Some(case_sensitive != 0);
    } else if type_id == 8 {
        let hotspot = reader.read_bytes(16)?;
        let mut hex = String::with_capacity(32);
        for b in hotspot {
            let _ = write!(hex, "{b:02x}");
        }
        q_obj.hotspot_hex = Some(hex);
    }

    // Хвост записи из FUN_004dd72c: uint32 + uint8
    let _tail_u32 = reader.read_u32()?;
    let _tail_u8 = reader.read_u8()?;

    Ok(q_obj)
}

/// Возвращает позицию сразу после UTF-16 строки с GUID в заголовке.
fn find_utf16_guid_end(data: &[u8]) -> Option<usize> {
    let mut pos = 0usize;
    while pos + 4 <= data.len() {
        let slen = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        if slen == 38 && pos + 4 + slen * 2 <= data.len() {
            let s = decode_utf16le(&data[pos + 4..pos + 4 + slen * 2]);
            if is_guid(s.trim()) {
                return Some(pos + 4 + slen * 2);
            }
        }
        pos += 1;
    }
    None
}

struct V10Header {
    topics: HashMap<u32, String>,
    questions_count: usize,
    questions_start: usize,
}

/// Разбирает группы и количество вопросов сразу после GUID.
/// Формат совпадает с MTFGroups из TS-реализации; поля настроек до GUID не нужны,
/// поэтому старые версии вроде 10.1.0.7 тоже поддерживаются.
fn parse_v10_groups(data: &[u8], start: usize) -> Option<V10Header> {
    let mut reader = Reader::new(data, start);
    let group_count = reader.read_u32().ok()? as usize;
    if group_count > 1_000 {
        return None;
    }
    let mut topics = HashMap::new();
    for _ in 0..group_count {
        let id = reader.read_u32().ok()?;
        let title = reader.read_utf16_str().ok()?;
        let description = reader.read_utf16_str().ok()?;
        let _questions_limit = reader.read_u32().ok()?;
        let _use_questions_limit = reader.read_u8().ok()?;
        let name = if !title.trim().is_empty() {
            title.trim().to_string()
        } else {
            description.trim().to_string()
        };
        if !name.is_empty() {
            topics.insert(id, name);
        }
    }
    let _use_groups_limit = reader.read_u8().ok()?;
    reader.read_bytes(25).ok()?;
    let questions_count = reader.read_u32().ok()? as usize;
    if questions_count > 100_000 {
        return None;
    }
    Some(V10Header {
        topics,
        questions_count,
        questions_start: reader.pos,
    })
}

fn u32_at(data: &[u8], pos: usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let bytes: [u8; 4] = data.get(pos..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Проверяет, что в позиции начинается правдоподобная запись вопроса 10.x
/// (layout AbstractTask из TS-реализации). Нужен для пропуска неизвестных типов.
fn looks_like_question_start(data: &[u8], pos: usize) -> bool {
    fn skip_string(data: &[u8], p: &mut usize, max_len: u32) -> Option<()> {
        let len = u32_at(data, *p)?;
        if len > max_len {
            return None;
        }
        *p = p
            .checked_add(4)?
            .checked_add((len as usize).checked_mul(2)?)?;
        if *p > data.len() {
            return None;
        }
        Some(())
    }
    fn check(data: &[u8], pos: usize) -> Option<bool> {
        let type_id = *data.get(pos)?;
        if type_id == 0 || type_id > 32 {
            return Some(false);
        }
        let formulations = u32_at(data, pos + 1)? as usize;
        if formulations > 100 {
            return Some(false);
        }
        let mut p = pos.checked_add(5)?;
        for _ in 0..formulations {
            skip_string(data, &mut p, 5_000_000)?;
        }
        skip_string(data, &mut p, 10_000)?; // photo
        skip_string(data, &mut p, 10_000)?; // media
        p = p.checked_add(8)?; // difficulty + timeLimit
        if p > data.len() {
            return Some(false);
        }
        skip_string(data, &mut p, 5_000_000)?; // prologue
        skip_string(data, &mut p, 5_000_000)?; // prompt
        p = p.checked_add(4)?; // promptCost
        if p > data.len() {
            return Some(false);
        }
        skip_string(data, &mut p, 5_000_000)?; // explanation
        p = p.checked_add(5)?; // groupId + shuffleAnswers
        Some(p <= data.len())
    }
    check(data, pos).unwrap_or(false)
}

fn find_next_question_start(data: &[u8], from: usize) -> Option<usize> {
    if from >= data.len() {
        return None;
    }
    (from..data.len()).find(|&pos| looks_like_question_start(data, pos))
}

fn parse_question_v10(
    reader: &mut Reader,
    topics: &HashMap<u32, String>,
    number: usize,
    is_last: bool,
) -> Result<Question, ParseError> {
    let type_id = reader.read_u8()?;

    // Общие поля задания (AbstractTask из TS-реализации):
    // formulationsCount, formulations[], photo, media, difficulty, timeLimit,
    // prologue, prompt, promptCost, explanation, groupId, shuffleAnswers.
    let formulations_count = reader.read_u32()? as usize;
    if formulations_count > 1_000 {
        return Err(ParseError::BadLength(formulations_count as u32));
    }
    let mut formulations = Vec::with_capacity(formulations_count);
    for _ in 0..formulations_count {
        formulations.push(reader.read_utf16_str()?);
    }
    let raw_question = formulations
        .iter()
        .find(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_default();

    let photo = reader.read_utf16_str()?;
    let _media = reader.read_utf16_str()?;
    let _difficulty = reader.read_u32()?;
    let _time_limit = reader.read_u32()?;
    let _prologue = reader.read_utf16_str()?;
    let raw_prompt = reader.read_utf16_str()?;
    let _prompt_cost = reader.read_u32()?;
    let _explanation = reader.read_utf16_str()?;
    let topic_id = reader.read_u32()?;
    let _shuffle_answers = reader.read_u8()?;

    let question = clean_rtf_text(&raw_question);
    let hint_text = clean_rtf_text(&raw_prompt);
    let has_picture = raw_question.contains("\\pict") || !photo.is_empty();

    let kind = QUESTION_TYPES
        .get(type_id.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("unknown")
        .to_string();
    let kind = if (1..=QUESTION_TYPES.len() as u8).contains(&type_id) {
        kind
    } else {
        format!("unknown_{type_id}")
    };
    let topic = topics
        .get(&topic_id)
        .cloned()
        .unwrap_or_else(|| format!("Тема #{topic_id}"));

    let mut q_obj = Question {
        type_id,
        kind,
        topic_id,
        topic,
        points: 0,
        question,
        hint: if hint_text.is_empty() {
            None
        } else {
            Some(hint_text)
        },
        image_index: None,
        has_picture,
        options: None,
        pairs: None,
        numeric_answer: None,
        numeric_ranges: None,
        check_number_order: None,
        text_answer: None,
        text_answers: None,
        case_sensitive: None,
        check_as_regexp: None,
        hotspot_hex: None,
        hotspot_regions: None,
        number,
    };

    if (1..=5).contains(&type_id) {
        let opt_count = reader.read_i32()?;
        if !(0..=10_000).contains(&opt_count) {
            return Err(ParseError::BadOptionCount(opt_count));
        }
        let mut options_raw = Vec::with_capacity(opt_count as usize);
        for _ in 0..opt_count {
            options_raw.push(clean_rtf_text(&reader.read_utf16_str()?));
        }

        let ans_count = reader.read_i32()?;
        if !(0..=10_000).contains(&ans_count) {
            return Err(ParseError::BadAnswerCount(ans_count));
        }
        let mut answers_vals = Vec::with_capacity(ans_count as usize);
        for _ in 0..ans_count {
            answers_vals.push(reader.read_i32()?);
        }

        if type_id == 4 {
            let right_count = reader.read_i32()?;
            if !(0..=10_000).contains(&right_count) {
                return Err(ParseError::BadOptionCount(right_count));
            }
            let mut right_items = Vec::with_capacity(right_count as usize);
            for _ in 0..right_count {
                right_items.push(clean_rtf_text(&reader.read_utf16_str()?));
            }
            let mut pairs = Vec::new();
            for (idx, left_txt) in options_raw.into_iter().enumerate() {
                if left_txt.is_empty() {
                    continue;
                }
                let target_idx = answers_vals.get(idx).copied().unwrap_or(0);
                let right_txt = if target_idx >= 1 && (target_idx as usize) <= right_items.len() {
                    Some(right_items[(target_idx - 1) as usize].clone())
                } else {
                    None
                };
                pairs.push(Pair {
                    left: left_txt,
                    right: right_txt,
                    match_index: target_idx,
                });
            }
            q_obj.pairs = Some(pairs);
        } else if type_id == 3 {
            let mut options = Vec::new();
            for (idx, opt_txt) in options_raw.into_iter().enumerate() {
                if opt_txt.is_empty() {
                    continue;
                }
                options.push(OptionItem {
                    text: opt_txt,
                    is_correct: None,
                    correct_position: answers_vals.get(idx).copied(),
                });
            }
            q_obj.options = Some(options);
        } else {
            let mut options = Vec::new();
            for (idx, opt_txt) in options_raw.into_iter().enumerate() {
                if opt_txt.is_empty() {
                    continue;
                }
                let val = answers_vals.get(idx).copied().unwrap_or(0);
                options.push(OptionItem {
                    text: opt_txt,
                    is_correct: Some(val == 1),
                    correct_position: None,
                });
            }
            q_obj.options = Some(options);
        }
    } else if type_id == 6 {
        // InputNumber: count u8, затем count × (from f64, to f64, label string),
        // в конце флаг checkNumberOrder.
        let range_count = reader.read_u8()? as usize;
        let mut ranges = Vec::with_capacity(range_count);
        for _ in 0..range_count {
            let from = reader.read_f64()?;
            let to = reader.read_f64()?;
            let label = reader.read_utf16_str()?;
            ranges.push(NumericRange { from, to, label });
        }
        let check_number_order = reader.read_u8()? != 0;
        if let Some(first) = ranges.first() {
            q_obj.numeric_answer = Some(NumericAnswer {
                value: first.from,
                tolerance: first.to,
                extra: 0.0,
                flag: u8::from(check_number_order),
            });
        }
        q_obj.numeric_ranges = Some(ranges);
        q_obj.check_number_order = Some(check_number_order);
    } else if type_id == 7 {
        // InputText: строка ответа (варианты через \r\n), caseSensitive, checkAsRegExp.
        let raw_answer = reader.read_utf16_str()?;
        let answer_text = clean_rtf_text(&raw_answer);
        let case_sensitive = reader.read_u8()? != 0;
        let check_as_regexp = reader.read_u8()? != 0;
        let answers: Vec<String> = if answer_text.is_empty() {
            Vec::new()
        } else {
            answer_text.split("\r\n").map(str::to_string).collect()
        };
        q_obj.text_answer = Some(answers.join("\n"));
        q_obj.text_answers = Some(answers);
        q_obj.case_sensitive = Some(case_sensitive);
        q_obj.check_as_regexp = Some(check_as_regexp);
    } else if type_id == 8 {
        // ImagePart: count u32, затем области с точками полигонов.
        let region_count = reader.read_u32()? as usize;
        if region_count > 100 {
            return Err(ParseError::BadLength(region_count as u32));
        }
        let mut regions = Vec::with_capacity(region_count);
        for _ in 0..region_count {
            let point_count = reader.read_u32()? as usize;
            if point_count > 10_000 {
                return Err(ParseError::BadLength(point_count as u32));
            }
            let mut points = Vec::with_capacity(point_count);
            for _ in 0..point_count {
                let x = reader.read_u32()?;
                let y = reader.read_u32()?;
                points.push([x, y]);
            }
            regions.push(points);
        }
        q_obj.hotspot_regions = Some(regions);
    } else if type_id == 9 {
        // Перестановка букв: в payload лежит правильное слово UTF-16.
        let answer = clean_rtf_text(&reader.read_utf16_str()?);
        q_obj.text_answer = Some(answer);
    } else {
        // Неизвестный тип: сохраняем текст вопроса и переходим к следующей
        // правдоподобной записи, чтобы файл всё равно можно было открыть.
        if is_last {
            reader.pos = reader.data.len();
            return Ok(q_obj);
        }
        let Some(next_pos) = find_next_question_start(reader.data, reader.pos) else {
            return Err(ParseError::Eof);
        };
        reader.pos = next_pos;
        return Ok(q_obj);
    }

    let _tail_u32 = reader.read_u32()?;
    let _tail_u8 = reader.read_u8()?;

    Ok(q_obj)
}

fn parse_unpacked_v10(unpacked: &[u8], version: String) -> Result<TestResult, ParseError> {
    let guid_end = find_utf16_guid_end(unpacked).ok_or(ParseError::NoQuestions)?;
    let header = parse_v10_groups(unpacked, guid_end).ok_or(ParseError::NoQuestions)?;

    let mut reader = Reader::new(unpacked, header.questions_start);
    let mut questions = Vec::with_capacity(header.questions_count);
    for i in 0..header.questions_count {
        let is_last = i + 1 == header.questions_count;
        let q = parse_question_v10(&mut reader, &header.topics, i + 1, is_last)?;
        questions.push(q);
    }

    Ok(TestResult {
        format: "MyTestX",
        version,
        questions_count: header.questions_count,
        questions,
    })
}

fn parse_unpacked_v3(unpacked: &[u8], version: String) -> Result<TestResult, ParseError> {
    let first_rtf = find_first_rtf(unpacked).ok_or(ParseError::NoQuestions)?;
    if first_rtf < 9 {
        return Err(ParseError::NoQuestions);
    }
    let q_count_offset = first_rtf - 9;
    let questions_count =
        u32::from_le_bytes(unpacked[q_count_offset..q_count_offset + 4].try_into().unwrap()) as usize;
    let topics = extract_v3_topics(&unpacked[..q_count_offset]).unwrap_or_default();

    let mut reader = Reader::new(unpacked, q_count_offset + 4);
    let mut questions = Vec::with_capacity(questions_count);
    for i in 0..questions_count {
        let q = parse_question(&mut reader, &topics, i + 1)?;
        questions.push(q);
    }

    Ok(TestResult {
        format: "MyTest",
        version,
        questions_count,
        questions,
    })
}

fn find_first_rtf(data: &[u8]) -> Option<usize> {
    data.windows(6).position(|w| w == b"{\\rtf1")
}

/// Полный разбор .mtf-файла (сырые байты) в модель результата.
/// Поддерживаются форматы 3.x (ASCII-заголовок `MyTest`) и 10.x (UTF-16LE `MyTestX`).
pub fn parse_mtf(raw: &[u8]) -> Result<TestResult, ParseError> {
    // MyTestXPro (.mtx и часть .mtf) начинается с открытого ASCII-заголовка,
    // а полезная нагрузка зашифрована/упакована иначе, чем в обычном MyTestX.
    if raw.starts_with(b"MyTestX\0") {
        return Err(ParseError::UnsupportedPro);
    }
    let decrypted = decrypt_mtf(raw);
    const UTF16_SIGNATURE: [u8; 14] = [
        b'M', 0, b'y', 0, b'T', 0, b'e', 0, b's', 0, b't', 0, b'X', 0,
    ];

    if decrypted.starts_with(b"MyTest") {
        if decrypted.len() < 10 {
            return Err(ParseError::BadSignature);
        }
        let ver_len = u32::from_le_bytes(decrypted[6..10].try_into().unwrap()) as usize;
        let ver_end = 10usize.checked_add(ver_len).ok_or(ParseError::TooShort)?;
        if ver_end > decrypted.len() {
            return Err(ParseError::TooShort);
        }
        let version = decode_cp1251(&decrypted[10..ver_end]);
        let packed = &decrypted[ver_end..];

        let mut decoder = flate2::read::ZlibDecoder::new(packed);
        let mut unpacked = Vec::new();
        decoder
            .read_to_end(&mut unpacked)
            .map_err(|e| ParseError::Zlib(e.to_string()))?;

        parse_unpacked_v3(&unpacked, version)
    } else if decrypted.starts_with(&UTF16_SIGNATURE) {
        if decrypted.len() < 18 {
            return Err(ParseError::BadSignature);
        }
        let ver_len = u32::from_le_bytes(decrypted[14..18].try_into().unwrap()) as usize;
        let ver_bytes = ver_len.checked_mul(2).ok_or(ParseError::TooShort)?;
        let ver_end = 18usize.checked_add(ver_bytes).ok_or(ParseError::TooShort)?;
        if ver_end > decrypted.len() {
            return Err(ParseError::TooShort);
        }
        let version = decode_utf16le(&decrypted[18..ver_end]);
        let packed = &decrypted[ver_end..];

        let mut decoder = flate2::read::ZlibDecoder::new(packed);
        let mut unpacked = Vec::new();
        decoder
            .read_to_end(&mut unpacked)
            .map_err(|e| ParseError::Zlib(e.to_string()))?;

        parse_unpacked_v10(&unpacked, version)
    } else {
        Err(ParseError::BadSignature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypt_roundtrip_state_machine() {
        // Проверяем, что расшифровка детерминирована и не паникует на пустом вводе.
        assert!(decrypt_mtf(&[]).is_empty());
        let enc = decrypt_mtf_with(&[0u8; 8], 0x00A9, 0x001C, 0x0001);
        assert_eq!(enc.len(), 8);
    }

    #[test]
    fn bad_signature_rejected() {
        let err = parse_mtf(b"not a mtf file at all").unwrap_err();
        assert!(matches!(err, ParseError::BadSignature));
    }

    #[test]
    fn clean_rtf_removes_service_groups_and_decodes_cp1251() {
        let raw = b"{\\rtf1\\ansi\\ansicpg1251{\\fonttbl{\\f0\\fname Times New Roman;}}\\viewkind4\\pard \\'cf\\'f0\\'e8\\'e2\\'e5\\'f2\\par\r\n}";
        assert_eq!(clean_rtf(raw), "Привет");
    }

    #[test]
    fn clean_rtf_strips_embedded_pict_group() {
        let raw = b"{\\rtf1\\ansi\\ansicpg1251\\viewkind4\\pard \\'cf\\'f0\\'e8\\'e2\\'e5\\'f2{\\pict\\wmetafile8\\picw100\\pich100 \r\n0100090000033ab4\r\n0000\r\n}\\par\r\n\\'ec\\'e8\\'f0 }";
        assert_eq!(clean_rtf(raw), "Привет мир");
    }

    #[test]
    fn clean_rtf_strips_nested_fonttbl() {
        let raw = b"{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0\\froman\\fcharset204{\\*\\fname Times New Roman;}Times New Roman CYR;}{\\f1\\fmodern{\\*\\fname Courier New;}Courier New CYR;}}\\viewkind4\\pard \\'d2\\'e5\\'ea\\'f1\\'f2 }";
        assert_eq!(clean_rtf(raw), "Текст");
    }

    #[test]
    fn clean_rtf_passthrough_for_plain_text() {
        let (bytes, _, _) = WINDOWS_1251.encode("просто текст");
        assert_eq!(clean_rtf(&bytes), "просто текст");
        assert_eq!(clean_rtf(&[]), "");
    }

    #[test]
    fn read_str_rejects_huge_length() {
        let data = 50_000_001u32.to_le_bytes();
        let mut r = Reader::new(&data, 0);
        assert!(matches!(r.read_str(), Err(ParseError::BadLength(_))));
    }

    #[test]
    fn parses_v3_points_separately_from_time_limit() {
        let mut data = vec![7]; // Text input.
        let question = b"{\\rtf1 Question}";
        data.extend_from_slice(&(question.len() as u32).to_le_bytes());
        data.extend_from_slice(question);
        data.extend_from_slice(&0u32.to_le_bytes()); // Hint.
        data.extend_from_slice(&3u32.to_le_bytes()); // Points.
        data.extend_from_slice(&60u32.to_le_bytes()); // Time limit.
        data.extend_from_slice(&[0; 16]); // Extra string, topic, metadata, flags.
        data.extend_from_slice(&3u32.to_le_bytes());
        data.extend_from_slice(b"yes");
        data.push(0); // Case-sensitive flag.
        data.extend_from_slice(&[0; 5]); // Record tail.

        let mut reader = Reader::new(&data, 0);
        let parsed = parse_question(&mut reader, &HashMap::new(), 1).unwrap();
        assert_eq!(parsed.points, 3);
        assert_eq!(parsed.image_index, None);
        assert!(!parsed.has_picture);
        assert_eq!(parsed.text_answer.as_deref(), Some("yes"));
        assert_eq!(reader.pos, data.len());
    }

    #[test]
    fn resolves_v3_topic_by_stored_id() {
        let mut data = Vec::new();
        data.extend_from_slice(&38u32.to_le_bytes());
        data.extend_from_slice(b"{0DD01807-5742-4B5A-8B02-67C1FF5EC765}");
        data.extend_from_slice(&2u32.to_le_bytes());
        for (id, name, description) in [
            (7u32, "First topic", "First description"),
            (2, "Second topic", "Second description"),
        ] {
            data.extend_from_slice(&id.to_le_bytes());
            for value in [name, description] {
                data.extend_from_slice(&(value.len() as u32).to_le_bytes());
                data.extend_from_slice(value.as_bytes());
            }
            data.extend_from_slice(&0u32.to_le_bytes());
            data.push(0);
        }
        data.extend_from_slice(&[0; 18]); // Remaining header fields.
        data.extend_from_slice(&1u32.to_le_bytes()); // Question count.
        data.push(7); // Text input.
        let question = b"{\\rtf1 Question}";
        data.extend_from_slice(&(question.len() as u32).to_le_bytes());
        data.extend_from_slice(question);
        data.extend_from_slice(&[0; 24]); // Fields before the topic ID.
        data.extend_from_slice(&2u32.to_le_bytes()); // Topic ID.
        data.extend_from_slice(&[0; 10]); // Empty answer, case flag, record tail.

        let result = parse_unpacked_v3(&data, "3.0.4.1".into()).unwrap();
        assert_eq!(result.format, "MyTest");
        assert_eq!(result.version, "3.0.4.1");
        assert_eq!(result.questions[0].topic_id, 2);
        assert_eq!(result.questions[0].topic, "Second topic");
    }

    fn push_u16(out: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
    }

    fn push_rtf(out: &mut Vec<u8>, text: &str) {
        push_u16(out, &format!(r"{{\rtf1\ansi {text}}}"));
    }

    fn push_v10_header(out: &mut Vec<u8>, groups: &[(u32, &str)], questions_count: u32) {
        push_u16(out, "{0DD01807-5742-4B5A-8B02-67C1FF5EC765}");
        out.extend_from_slice(&(groups.len() as u32).to_le_bytes());
        for (id, title) in groups {
            out.extend_from_slice(&id.to_le_bytes());
            push_u16(out, title);
            push_u16(out, "Описание");
            out.extend_from_slice(&20u32.to_le_bytes());
            out.push(1);
        }
        out.push(0); // useGroupsLimit
        out.extend_from_slice(&[0u8; 25]);
        out.extend_from_slice(&questions_count.to_le_bytes());
    }

    fn push_v10_common(
        out: &mut Vec<u8>,
        type_id: u8,
        question: Option<&str>,
        photo: &str,
        prompt: Option<&str>,
        topic_id: u32,
    ) {
        out.push(type_id);
        out.extend_from_slice(&5u32.to_le_bytes()); // formulationsCount
        match question {
            Some(q) => push_rtf(out, q),
            None => push_u16(out, ""),
        }
        for _ in 0..4 {
            push_u16(out, "");
        }
        push_u16(out, photo);
        push_u16(out, ""); // media
        out.extend_from_slice(&1u32.to_le_bytes()); // difficulty
        out.extend_from_slice(&0u32.to_le_bytes()); // timeLimit
        push_u16(out, ""); // prologue
        match prompt {
            Some(p) => push_rtf(out, p),
            None => push_u16(out, ""),
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // promptCost
        push_u16(out, ""); // explanation
        out.extend_from_slice(&topic_id.to_le_bytes());
        out.push(1); // shuffleAnswers
    }

    fn push_v10_tail(out: &mut Vec<u8>) {
        out.extend_from_slice(&[0u8; 5]);
    }

    #[test]
    fn parses_v10_canonical_layout_and_hint() {
        let mut buf = Vec::new();
        push_v10_header(
            &mut buf,
            &[(0, "Общий список заданий"), (1, "Тема А")],
            1,
        );
        push_v10_common(&mut buf, 1, Some("Привет"), "", Some("Подсказка"), 1);
        buf.extend_from_slice(&2i32.to_le_bytes());
        push_rtf(&mut buf, "верно");
        push_rtf(&mut buf, "неверно");
        buf.extend_from_slice(&2i32.to_le_bytes());
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes());
        push_v10_tail(&mut buf);
        buf.extend_from_slice(&0u32.to_le_bytes()); // ресурсы

        let res = parse_unpacked_v10(&buf, "10.2.0.3".to_string()).unwrap();
        assert_eq!(res.format, "MyTestX");
        assert_eq!(res.version, "10.2.0.3");
        assert_eq!(res.questions_count, 1);
        let q = &res.questions[0];
        assert_eq!(q.type_id, 1);
        assert_eq!(q.kind, "single_choice");
        assert_eq!(q.points, 0);
        assert_eq!(q.question, "Привет");
        assert_eq!(q.hint.as_deref(), Some("Подсказка"));
        assert_eq!(q.topic_id, 1);
        assert_eq!(q.topic, "Тема А");
        let opts = q.options.as_ref().unwrap();
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0].text, "верно");
        assert_eq!(opts[0].is_correct, Some(true));
        assert_eq!(opts[1].text, "неверно");
        assert_eq!(opts[1].is_correct, Some(false));
    }

    #[test]
    fn parses_v10_numeric_ranges_and_check_order() {
        let mut buf = Vec::new();
        push_v10_header(&mut buf, &[(0, "Общий список заданий")], 1);
        push_v10_common(&mut buf, 6, Some("Найди корни"), "", None, 0);
        buf.push(2); // количество диапазонов
        for (from, to, label) in [(2.0f64, 2.0f64, "x1="), (-9.0, 1.0, "x2=")] {
            buf.extend_from_slice(&from.to_le_bytes());
            buf.extend_from_slice(&to.to_le_bytes());
            push_u16(&mut buf, label);
        }
        buf.push(0); // checkNumberOrder = false
        push_v10_tail(&mut buf);
        buf.extend_from_slice(&0u32.to_le_bytes());

        let res = parse_unpacked_v10(&buf, "10.2.0.2".to_string()).unwrap();
        let q = &res.questions[0];
        assert_eq!(q.type_id, 6);
        assert_eq!(q.kind, "numeric_input");
        assert_eq!(
            q.numeric_ranges.as_deref(),
            Some(
                &[
                    NumericRange {
                        from: 2.0,
                        to: 2.0,
                        label: "x1=".to_string(),
                    },
                    NumericRange {
                        from: -9.0,
                        to: 1.0,
                        label: "x2=".to_string(),
                    },
                ][..]
            )
        );
        assert_eq!(q.check_number_order, Some(false));
        let num = q.numeric_answer.as_ref().unwrap();
        assert_eq!(num.value, 2.0);
        assert_eq!(num.tolerance, 2.0);
        assert_eq!(num.flag, 0);
    }

    #[test]
    fn parses_v10_questions_with_empty_text_and_image() {
        let mut buf = Vec::new();
        push_v10_header(&mut buf, &[(0, "Общий список заданий")], 2);

        // Первый вопрос без текста (как в «Зачет по инфе.mtf»), но с картинкой.
        push_v10_common(&mut buf, 1, None, "{495973C7-4673-4C93-8499-929753ABF3A0}.jpg", None, 0);
        buf.extend_from_slice(&1i32.to_le_bytes());
        push_rtf(&mut buf, "да");
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&1i32.to_le_bytes());
        push_v10_tail(&mut buf);

        // Второй — обычный вопрос.
        push_v10_common(&mut buf, 1, Some("Второй вопрос"), "", None, 0);
        buf.extend_from_slice(&1i32.to_le_bytes());
        push_rtf(&mut buf, "ответ");
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&1i32.to_le_bytes());
        push_v10_tail(&mut buf);
        buf.extend_from_slice(&0u32.to_le_bytes());

        let res = parse_unpacked_v10(&buf, "10.2.0.3".to_string()).unwrap();
        assert_eq!(res.questions_count, 2);
        assert_eq!(res.questions[0].question, "");
        assert!(res.questions[0].has_picture);
        assert_eq!(res.questions[1].question, "Второй вопрос");
    }

    #[test]
    fn parses_v10_text_input_flags_and_answers() {
        let mut buf = Vec::new();
        push_v10_header(&mut buf, &[(0, "Общий список заданий")], 1);
        push_v10_common(&mut buf, 7, Some("Текстовый вопрос"), "", None, 0);
        push_u16(&mut buf, "t=TN\r\nt=NT");
        buf.push(0); // caseSensitive
        buf.push(1); // checkAsRegExp
        push_v10_tail(&mut buf);
        buf.extend_from_slice(&0u32.to_le_bytes());

        let res = parse_unpacked_v10(&buf, "10.2.0.2".to_string()).unwrap();
        let q = &res.questions[0];
        assert_eq!(q.kind, "text_input");
        assert_eq!(q.text_answer.as_deref(), Some("t=TN\nt=NT"));
        assert_eq!(
            q.text_answers.as_deref(),
            Some(&["t=TN".to_string(), "t=NT".to_string()][..])
        );
        assert_eq!(q.case_sensitive, Some(false));
        assert_eq!(q.check_as_regexp, Some(true));
    }

    #[test]
    fn parses_v10_hotspot_polygons_and_word_scramble() {
        let mut buf = Vec::new();
        push_v10_header(&mut buf, &[(0, "Общий список заданий")], 2);

        push_v10_common(&mut buf, 8, Some("Область на картинке"), "pic.bmp", None, 0);
        buf.extend_from_slice(&1u32.to_le_bytes()); // областей
        buf.extend_from_slice(&4u32.to_le_bytes()); // точек
        for (x, y) in [(139u32, 93u32), (274, 93), (274, 182), (139, 182)] {
            buf.extend_from_slice(&x.to_le_bytes());
            buf.extend_from_slice(&y.to_le_bytes());
        }
        push_v10_tail(&mut buf);

        push_v10_common(&mut buf, 9, Some("Перестановка букв"), "", None, 0);
        push_u16(&mut buf, "СЕНТЯБРЬ");
        push_v10_tail(&mut buf);
        buf.extend_from_slice(&0u32.to_le_bytes());

        let res = parse_unpacked_v10(&buf, "10.2.0.1".to_string()).unwrap();
        assert_eq!(res.questions_count, 2);
        assert_eq!(res.questions[0].kind, "hotspot");
        assert!(res.questions[0].has_picture);
        assert_eq!(
            res.questions[0].hotspot_regions.as_deref(),
            Some(&[[[139, 93], [274, 93], [274, 182], [139, 182]]].map(|points| points.to_vec())[..])
        );
        assert_eq!(res.questions[1].kind, "word_scramble");
        assert_eq!(res.questions[1].text_answer.as_deref(), Some("СЕНТЯБРЬ"));
    }

    #[test]
    fn skips_unknown_v10_question_type() {
        let mut buf = Vec::new();
        push_v10_header(&mut buf, &[(0, "Общий список заданий")], 2);

        push_v10_common(&mut buf, 15, Some("Неизвестный тип"), "", None, 0);
        buf.extend_from_slice(&[0xAA; 12]);
        push_v10_tail(&mut buf);

        push_v10_common(&mut buf, 1, Some("Обычный вопрос"), "", None, 0);
        buf.extend_from_slice(&2i32.to_le_bytes());
        push_rtf(&mut buf, "да");
        push_rtf(&mut buf, "нет");
        buf.extend_from_slice(&2i32.to_le_bytes());
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes());
        push_v10_tail(&mut buf);
        buf.extend_from_slice(&0u32.to_le_bytes());

        let res = parse_unpacked_v10(&buf, "10.2.0.3".to_string()).unwrap();
        assert_eq!(res.questions_count, 2);
        assert_eq!(res.questions[0].kind, "unknown_15");
        assert_eq!(res.questions[0].question, "Неизвестный тип");
        assert_eq!(res.questions[1].kind, "single_choice");
        assert_eq!(res.questions[1].options.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn rejects_mytestxpro_header() {
        let err = parse_mtf(b"MyTestX\0\0\0\0\0payload").unwrap_err();
        assert!(matches!(err, ParseError::UnsupportedPro));
    }
}
