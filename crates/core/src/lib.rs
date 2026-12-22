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
    pub text_answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_sensitive: Option<bool>,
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

fn extract_topics(header: &[u8]) -> HashMap<u32, String> {
    let mut strings: Vec<String> = Vec::new();
    let mut guid_end: Option<usize> = None;
    let mut pos = 0usize;
    while pos + 4 <= header.len() {
        let slen = u32::from_le_bytes(header[pos..pos + 4].try_into().unwrap()) as usize;
        if (2..=500).contains(&slen) && pos + 4 + slen <= header.len() {
            let chunk = &header[pos + 4..pos + 4 + slen];
            if chunk.iter().all(|&b| b >= 32) {
                let decoded = decode_cp1251(chunk);
                let s = decoded.trim();
                if !s.is_empty() {
                    if is_guid(s) {
                        guid_end = Some(pos + 4 + slen);
                    } else if !s.starts_with('{') && guid_end.is_some_and(|g| pos >= g) {
                        strings.push(s.to_string());
                    }
                }
                pos += 4 + slen;
                continue;
            }
        }
        pos += 1;
    }
    // До GUID в заголовке лежит имя генератора (например, 11AStoSer) — его не берём.
    if guid_end.is_none() && !strings.is_empty() {
        strings.remove(0);
    }
    // В MyTestX после GUID идут названия тем; topic_id=0 — «без темы».
    strings
        .into_iter()
        .enumerate()
        .map(|(idx, name)| (idx as u32, name))
        .collect()
}

fn parse_question(reader: &mut Reader, topics: &HashMap<u32, String>, number: usize) -> Result<Question, ParseError> {
    let type_id = reader.read_u8()?;
    let raw_question = reader.read_str()?;
    let has_picture = contains_pict(&raw_question);
    let question = clean_rtf(&raw_question);
    let hint_text = clean_rtf(&reader.read_str()?);
    let image_idx = reader.read_u32()?;
    let points = reader.read_u32()?;
    let _extra_str = clean_rtf(&reader.read_str()?);
    let topic_id = reader.read_u32()?;
    let _meta_str = clean_rtf(&reader.read_str()?);
    let _flags = reader.read_u32()?;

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
        image_index: if image_idx != 0 { Some(image_idx) } else { None },
        has_picture,
        options: None,
        pairs: None,
        numeric_answer: None,
        text_answer: None,
        case_sensitive: None,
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

const UTF16_RTF_PATTERN: [u8; 12] = [
    b'{', 0, b'\\', 0, b'r', 0, b't', 0, b'f', 0, b'1', 0,
];

fn find_utf16_rtf(data: &[u8], start: usize) -> Option<usize> {
    if start >= data.len() {
        return None;
    }
    data[start..]
        .windows(UTF16_RTF_PATTERN.len())
        .position(|w| w == UTF16_RTF_PATTERN)
        .map(|p| start + p)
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

fn extract_topics_v10(header: &[u8], start: usize) -> HashMap<u32, String> {
    // В заголовке 10.x сразу после GUID идёт количество тем, затем записи:
    // id u32, название (UTF-16), описание (UTF-16), u32, u8.
    fn read_u32_at(data: &[u8], pos: usize) -> Option<u32> {
        let bytes = data.get(pos..pos + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    if let Some(count) = read_u32_at(header, start) {
        let count = count as usize;
        if (1..=1_000).contains(&count) {
            let mut topics = HashMap::new();
            let mut pos = start + 4;
            let mut valid = true;
            for _ in 0..count {
                let Some(id) = read_u32_at(header, pos) else {
                    valid = false;
                    break;
                };
                pos += 4;
                let mut names = Vec::with_capacity(2);
                for _ in 0..2 {
                    let Some(slen) = read_u32_at(header, pos) else {
                        valid = false;
                        break;
                    };
                    let slen = slen as usize;
                    if slen > 500 || pos + 4 + slen * 2 > header.len() {
                        valid = false;
                        break;
                    }
                    let decoded = decode_utf16le(&header[pos + 4..pos + 4 + slen * 2]);
                    names.push(decoded.trim().to_string());
                    pos += 4 + slen * 2;
                }
                if !valid || pos + 5 > header.len() {
                    valid = false;
                    break;
                }
                let _value = u32::from_le_bytes(header[pos..pos + 4].try_into().unwrap());
                let _flag = header[pos + 4];
                pos += 5;
                let name = names
                    .first()
                    .filter(|s| !s.is_empty())
                    .or_else(|| names.get(1).filter(|s| !s.is_empty()))
                    .cloned();
                let Some(name) = name else {
                    valid = false;
                    break;
                };
                topics.insert(id, name);
            }
            if valid {
                return topics;
            }
        }
    }

    // Резервный вариант для нестандартных заголовков: сканируем строки.
    let mut strings = Vec::new();
    let mut pos = start;
    while pos + 4 <= header.len() {
        let slen = u32::from_le_bytes(header[pos..pos + 4].try_into().unwrap()) as usize;
        if (1..=500).contains(&slen) && pos + 4 + slen * 2 <= header.len() {
            let decoded = decode_utf16le(&header[pos + 4..pos + 4 + slen * 2]);
            let s = decoded.trim();
            if !s.is_empty()
                && !s.starts_with('{')
                && !s.chars().any(|c| c.is_control())
                && s.chars().any(|c| c.is_alphanumeric())
            {
                strings.push(s.to_string());
                pos += 4 + slen * 2;
                continue;
            }
        }
        pos += 1;
    }
    strings
        .into_iter()
        .enumerate()
        .map(|(idx, name)| (idx as u32, name))
        .collect()
}

fn u32_at(data: &[u8], pos: usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let bytes: [u8; 4] = data.get(pos..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Проверяет, что в позиции начинается правдоподобная запись вопроса 10.x.
/// Используется автодетектором для выбора варианта layout по границе следующего вопроса.
fn looks_like_question_start(data: &[u8], pos: usize) -> bool {
    fn check(data: &[u8], pos: usize) -> Option<bool> {
        let type_id = *data.get(pos)?;
        if type_id == 0 || type_id > 32 {
            return Some(false);
        }
        let points = u32_at(data, pos + 1)?;
        if points > 1_000_000 {
            return Some(false);
        }
        let mut p = pos + 5;
        let q_len = u32_at(data, p)? as usize;
        if !(1..=5_000_000).contains(&q_len) {
            return Some(false);
        }
        p += 4;
        let q_end = p.checked_add(q_len.checked_mul(2)?)?;
        if q_end > data.len() {
            return Some(false);
        }
        let first = u16::from_le_bytes([data[p], data[p + 1]]);
        if first != 0x007B && !char::from_u32(first as u32).is_some_and(|c| c.is_alphanumeric()) {
            return Some(false);
        }
        p = q_end;
        let h_len = u32_at(data, p)? as usize;
        if h_len > 5_000_000 {
            return Some(false);
        }
        p = p
            .checked_add(4)?
            .checked_add(h_len.checked_mul(2)?)?;
        if p > data.len() {
            return Some(false);
        }
        p = p.checked_add(12)?;
        if p > data.len() {
            return Some(false);
        }
        let image_len = u32_at(data, p)? as usize;
        if image_len > 1_000 {
            return Some(false);
        }
        p = p
            .checked_add(4)?
            .checked_add(image_len.checked_mul(2)?)?;
        p = p.checked_add(33)?; // 8 x u32 + флаг перед данными вопроса
        Some(p <= data.len())
    }
    check(data, pos).unwrap_or(false)
}

/// Проверяет, что после последнего вопроса начинается таблица вложений (или конец файла).
fn looks_like_trailer(data: &[u8], pos: usize) -> bool {
    if pos == data.len() {
        return true;
    }
    if pos > data.len() || data.len() - pos < 4 {
        return false;
    }
    let Some(count) = u32_at(data, pos) else {
        return false;
    };
    let count = count as usize;
    if count > 1_000 {
        return false;
    }
    if count == 0 {
        return true;
    }
    let Some(slen) = u32_at(data, pos + 4) else {
        return false;
    };
    let slen = slen as usize;
    if !(1..=1_000).contains(&slen) {
        return false;
    }
    let start = pos + 8;
    let Some(end) = start.checked_add(slen.saturating_mul(2)) else {
        return false;
    };
    if end > data.len() {
        return false;
    }
    let first = u16::from_le_bytes([data[start], data[start + 1]]);
    char::from_u32(first as u32)
        .is_some_and(|c| c.is_alphanumeric() || c == '{' || c == '/' || c == '\\')
}

fn find_next_question_start(data: &[u8], from: usize) -> Option<usize> {
    if from >= data.len() {
        return None;
    }
    (from..data.len()).find(|&pos| looks_like_question_start(data, pos))
}

fn parse_type7_variant<'a>(
    start: Reader<'a>,
    legacy_extra: bool,
) -> Result<(Reader<'a>, String, bool), ParseError> {
    let mut reader = start;
    let answer = clean_rtf_text(&reader.read_utf16_str()?);
    let case_sensitive = reader.read_u8()? != 0;
    if legacy_extra {
        let _ = reader.read_u8()?;
    }
    let _tail_u32 = reader.read_u32()?;
    let _tail_u8 = reader.read_u8()?;
    Ok((reader, answer, case_sensitive))
}

#[derive(Clone)]
enum HotspotPayload {
    Legacy(HotspotRegions),
    Fixed(String),
}

fn parse_type8_legacy<'a>(
    start: Reader<'a>,
) -> Result<(Reader<'a>, HotspotRegions), ParseError> {
    let mut reader = start;
    let region_count = reader.read_u32()? as usize;
    if !(1..=100).contains(&region_count) {
        return Err(ParseError::BadLength(region_count as u32));
    }
    let mut regions = Vec::with_capacity(region_count);
    for _ in 0..region_count {
        let point_count = reader.read_u32()? as usize;
        if !(1..=1_000).contains(&point_count) {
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
    let _tail_u32 = reader.read_u32()?;
    let _tail_u8 = reader.read_u8()?;
    Ok((reader, regions))
}

fn parse_type8_fixed<'a>(start: Reader<'a>) -> Result<(Reader<'a>, String), ParseError> {
    let mut reader = start;
    let hotspot = reader.read_bytes(16)?;
    let mut hex = String::with_capacity(32);
    for b in hotspot {
        let _ = write!(hex, "{b:02x}");
    }
    let _tail_u32 = reader.read_u32()?;
    let _tail_u8 = reader.read_u8()?;
    Ok((reader, hex))
}

fn parse_question_v10(
    reader: &mut Reader,
    topics: &HashMap<u32, String>,
    number: usize,
    is_last: bool,
    prefer_legacy_layout: bool,
) -> Result<Question, ParseError> {
    let type_id = reader.read_u8()?;
    let points = reader.read_u32()?;
    let raw_question = reader.read_utf16_str()?;
    let question = clean_rtf_text(&raw_question);
    let hint_text = clean_rtf_text(&reader.read_utf16_str()?);
    // 10.x: 3 служебных u32, имя прикреплённой картинки (UTF-16), затем 8 u32.
    for _ in 0..3 {
        let _ = reader.read_u32()?;
    }
    let image_file = reader.read_utf16_str()?;
    let mut meta = [0u32; 8];
    for value in &mut meta {
        *value = reader.read_u32()?;
    }
    let has_picture = raw_question.contains("\\pict") || !image_file.is_empty();
    // Последнее служебное u32 — идентификатор темы (0-based, как id в заголовке).
    let topic_id = meta[7];
    let _pre_options_flag = reader.read_u8()?;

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
        text_answer: None,
        case_sensitive: None,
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
        // В 10.x: u8, значение f64, допуск f64, u32, u8 (22 байта).
        let _type6_prefix = reader.read_u8()?;
        let val1 = reader.read_f64()?;
        let val2 = reader.read_f64()?;
        let _type6_extra = reader.read_u32()?;
        let flag6 = reader.read_u8()?;
        q_obj.numeric_answer = Some(NumericAnswer {
            value: val1,
            tolerance: val2,
            extra: 0.0,
            flag: flag6,
        });
    } else if type_id == 7 {
        // В 10.2.0.1 после ответа есть дополнительный байт; в более новых версиях его нет.
        // Автодетектор пробует оба варианта и выбирает тот, что попадает в границу
        // следующей записи (или в таблицу вложений для последнего вопроса).
        let start = *reader;
        let variants = if prefer_legacy_layout {
            [true, false]
        } else {
            [false, true]
        };
        let mut chosen = None;
        let mut fallback = None;
        for legacy_extra in variants {
            if let Ok((next_reader, answer, case_sensitive)) =
                parse_type7_variant(start, legacy_extra)
            {
                if fallback.is_none() {
                    fallback = Some((next_reader, answer.clone(), case_sensitive));
                }
                let boundary_ok = if is_last {
                    looks_like_trailer(start.data, next_reader.pos)
                } else {
                    looks_like_question_start(start.data, next_reader.pos)
                };
                if boundary_ok {
                    chosen = Some((next_reader, answer, case_sensitive));
                    break;
                }
            }
        }
        let selected = if is_last { chosen.or(fallback) } else { chosen };
        let Some((next_reader, answer, case_sensitive)) = selected else {
            return Err(ParseError::Eof);
        };
        *reader = next_reader;
        q_obj.text_answer = Some(answer);
        q_obj.case_sensitive = Some(case_sensitive);
        return Ok(q_obj);
    } else if type_id == 8 {
        // 10.2.0.1 хранит список областей с точками полигонов;
        // более новые версии — фиксированные 16 байт. Выбираем по границе записи.
        let start = *reader;
        let variants = if prefer_legacy_layout {
            [true, false]
        } else {
            [false, true]
        };
        let mut chosen = None;
        let mut fallback = None;
        for legacy in variants {
            let parsed = if legacy {
                parse_type8_legacy(start).map(|(r, regions)| (r, HotspotPayload::Legacy(regions)))
            } else {
                parse_type8_fixed(start).map(|(r, hex)| (r, HotspotPayload::Fixed(hex)))
            };
            if let Ok((next_reader, payload)) = parsed {
                if fallback.is_none() {
                    fallback = Some((next_reader, payload.clone()));
                }
                let boundary_ok = if is_last {
                    looks_like_trailer(start.data, next_reader.pos)
                } else {
                    looks_like_question_start(start.data, next_reader.pos)
                };
                if boundary_ok {
                    chosen = Some((next_reader, payload));
                    break;
                }
            }
        }
        let selected = if is_last { chosen.or(fallback) } else { chosen };
        let Some((next_reader, payload)) = selected else {
            return Err(ParseError::Eof);
        };
        *reader = next_reader;
        match payload {
            HotspotPayload::Legacy(regions) => q_obj.hotspot_regions = Some(regions),
            HotspotPayload::Fixed(hex) => q_obj.hotspot_hex = Some(hex),
        }
        return Ok(q_obj);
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
    let first_question_rtf = find_utf16_rtf(unpacked, guid_end).ok_or(ParseError::NoQuestions)?;
    if first_question_rtf < 13 {
        return Err(ParseError::NoQuestions);
    }
    let q_count_offset = first_question_rtf - 13;
    let questions_count =
        u32::from_le_bytes(unpacked[q_count_offset..q_count_offset + 4].try_into().unwrap()) as usize;
    if questions_count > 100_000 {
        return Err(ParseError::NoQuestions);
    }
    let topics = extract_topics_v10(unpacked, guid_end);
    let prefer_legacy_layout = version == "10.2.0.1";

    let mut reader = Reader::new(unpacked, first_question_rtf - 9);
    let mut questions = Vec::with_capacity(questions_count);
    for i in 0..questions_count {
        let is_last = i + 1 == questions_count;
        let q = parse_question_v10(&mut reader, &topics, i + 1, is_last, prefer_legacy_layout)?;
        questions.push(q);
    }

    Ok(TestResult {
        format: "MyTestX",
        version,
        questions_count,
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
    let topics = extract_topics(&unpacked[..q_count_offset]);

    let mut reader = Reader::new(unpacked, q_count_offset + 4);
    let mut questions = Vec::with_capacity(questions_count);
    for i in 0..questions_count {
        let q = parse_question(&mut reader, &topics, i + 1)?;
        questions.push(q);
    }

    Ok(TestResult {
        format: "MyTestX",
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
    fn parses_v10_utf16_unpacked_stream() {
        fn push_u16(out: &mut Vec<u8>, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            out.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        fn push_rtf(out: &mut Vec<u8>, body: &str) {
            let rtf = format!(
                r"{{\rtf1\ansi\ansicpg1251\deff0{{\fonttbl{{\f0\fnil Times New Roman;}}}}\pard {body}\par
}}"
            );
            push_u16(out, &rtf);
        }

        let mut buf = Vec::new();
        push_u16(&mut buf, "Тест");
        buf.push(1);
        buf.extend_from_slice(&[0u8; 16]);
        push_u16(&mut buf, "{0DD01807-5742-4B5A-8B02-67C1FF5EC765}");
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        push_u16(&mut buf, "Общий список заданий");
        push_u16(&mut buf, "Основная тема. Ее удалить нельзя.");
        buf.extend_from_slice(&[0u8; 12]);
        buf.extend_from_slice(&1u32.to_le_bytes()); // количество вопросов

        // Вопрос: тип, баллы, RTF-текст.
        buf.push(1);
        buf.extend_from_slice(&5u32.to_le_bytes());
        push_rtf(&mut buf, r"\'cf\'f0\'e8\'e2\'e5\'f2");
        // Подсказка (пустая), 3 служебных u32, пустое имя картинки, 8 u32.
        push_u16(&mut buf, "");
        for _ in 0..3 {
            buf.extend_from_slice(&0u32.to_le_bytes());
        }
        push_u16(&mut buf, "");
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        for _ in 0..6 {
            buf.extend_from_slice(&0u32.to_le_bytes());
        }
        buf.push(1); // флаг перед количеством вариантов
        buf.extend_from_slice(&2i32.to_le_bytes()); // opt_count
        push_rtf(&mut buf, "верно");
        push_rtf(&mut buf, "неверно");
        buf.extend_from_slice(&2i32.to_le_bytes()); // ans_count
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 5]); // хвост u32 + u8
        buf.extend_from_slice(&[0u8; 4]); // хвост файла

        let res = parse_unpacked_v10(&buf, "10.2.0.3".to_string()).unwrap();
        assert_eq!(res.version, "10.2.0.3");
        assert_eq!(res.questions_count, 1);
        let q = &res.questions[0];
        assert_eq!(q.type_id, 1);
        assert_eq!(q.kind, "single_choice");
        assert_eq!(q.points, 5);
        assert_eq!(q.question, "Привет");
        assert_eq!(q.topic_id, 0);
        assert_eq!(q.topic, "Общий список заданий");
        let opts = q.options.as_ref().unwrap();
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0].text, "верно");
        assert_eq!(opts[0].is_correct, Some(true));
        assert_eq!(opts[1].text, "неверно");
        assert_eq!(opts[1].is_correct, Some(false));
    }

    #[test]
    fn parses_v10_topics_and_numeric_question() {
        fn push_u16(out: &mut Vec<u8>, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            out.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        fn push_topic(out: &mut Vec<u8>, id: u32, name: &str, desc: &str) {
            out.extend_from_slice(&id.to_le_bytes());
            push_u16(out, name);
            push_u16(out, desc);
            out.extend_from_slice(&20u32.to_le_bytes());
            out.push(1);
        }

        let mut buf = Vec::new();
        push_u16(&mut buf, "Тест");
        buf.push(1);
        buf.extend_from_slice(&[0u8; 16]);
        push_u16(&mut buf, "{0DD01807-5742-4B5A-8B02-67C1FF5EC765}");
        buf.extend_from_slice(&2u32.to_le_bytes()); // количество тем
        push_topic(&mut buf, 0, "Общий список заданий", "Основная тема");
        push_topic(&mut buf, 1, "Тема А", "Описание");
        buf.extend_from_slice(&0u32.to_le_bytes()); // флаги/настройки
        buf.extend_from_slice(&1u32.to_le_bytes()); // количество вопросов

        buf.push(6); // числовой вопрос
        buf.extend_from_slice(&5u32.to_le_bytes());
        push_u16(&mut buf, r"{\rtf1\ansi Число}");
        push_u16(&mut buf, ""); // подсказка
        for _ in 0..3 {
            buf.extend_from_slice(&0u32.to_le_bytes());
        }
        push_u16(&mut buf, ""); // имя картинки
        for _ in 0..7 {
            buf.extend_from_slice(&0u32.to_le_bytes());
        }
        buf.extend_from_slice(&1u32.to_le_bytes()); // post[7] — id темы
        buf.push(1); // флаг перед данными вопроса
        buf.push(1); // тип 6: u8
        buf.extend_from_slice(&32.0f64.to_le_bytes());
        buf.extend_from_slice(&32.0f64.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.push(1);
        buf.extend_from_slice(&[0u8; 5]); // хвост u32 + u8
        buf.extend_from_slice(&[0u8; 4]); // хвост файла

        let res = parse_unpacked_v10(&buf, "10.2.0.2".to_string()).unwrap();
        assert_eq!(res.questions_count, 1);
        let q = &res.questions[0];
        assert_eq!(q.type_id, 6);
        assert_eq!(q.kind, "numeric_input");
        assert_eq!(q.topic_id, 1);
        assert_eq!(q.topic, "Тема А");
        let num = q.numeric_answer.as_ref().unwrap();
        assert_eq!(num.value, 32.0);
        assert_eq!(num.tolerance, 32.0);
        assert_eq!(num.flag, 1);
    }

    #[test]
    fn parses_v10_question_with_image_filename() {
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
        fn push_topic(out: &mut Vec<u8>, id: u32, name: &str) {
            out.extend_from_slice(&id.to_le_bytes());
            push_u16(out, name);
            push_u16(out, "");
            out.extend_from_slice(&20u32.to_le_bytes());
            out.push(1);
        }

        let mut buf = Vec::new();
        push_u16(&mut buf, "Тест");
        buf.push(1);
        buf.extend_from_slice(&[0u8; 16]);
        push_u16(&mut buf, "{0DD01807-5742-4B5A-8B02-67C1FF5EC765}");
        buf.extend_from_slice(&2u32.to_le_bytes());
        push_topic(&mut buf, 0, "Общий список заданий");
        push_topic(&mut buf, 1, "Тема с картинкой");
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes()); // количество вопросов

        buf.push(1);
        buf.extend_from_slice(&5u32.to_le_bytes());
        push_rtf(&mut buf, "Вопрос с картинкой");
        push_u16(&mut buf, ""); // подсказка
        for _ in 0..3 {
            buf.extend_from_slice(&0u32.to_le_bytes());
        }
        push_u16(&mut buf, "{495973C7-4673-4C93-8499-929753ABF3A0}.jpg");
        let mut post = [0u32; 8];
        post[1] = 1;
        post[7] = 1; // id темы
        for value in post {
            buf.extend_from_slice(&value.to_le_bytes());
        }
        buf.push(1); // флаг перед вариантами
        buf.extend_from_slice(&2i32.to_le_bytes());
        push_rtf(&mut buf, "верно");
        push_rtf(&mut buf, "неверно");
        buf.extend_from_slice(&2i32.to_le_bytes());
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 5]);
        buf.extend_from_slice(&[0u8; 4]);

        let res = parse_unpacked_v10(&buf, "10.2.0.2".to_string()).unwrap();
        assert_eq!(res.questions_count, 1);
        let q = &res.questions[0];
        assert_eq!(q.question, "Вопрос с картинкой");
        assert!(q.has_picture);
        assert_eq!(q.topic_id, 1);
        assert_eq!(q.topic, "Тема с картинкой");
        let opts = q.options.as_ref().unwrap();
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0].text, "верно");
        assert_eq!(opts[0].is_correct, Some(true));
    }

    #[test]
    fn autodetects_v10_legacy_question_layouts() {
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
        fn push_common(out: &mut Vec<u8>, type_id: u8, question: &str) {
            out.push(type_id);
            out.extend_from_slice(&5u32.to_le_bytes());
            push_rtf(out, question);
            push_u16(out, ""); // подсказка
            for _ in 0..3 {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            push_u16(out, ""); // имя картинки
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            for _ in 0..6 {
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            out.push(1); // флаг перед payload
        }
        fn push_tail(out: &mut Vec<u8>) {
            out.extend_from_slice(&0u32.to_le_bytes());
            out.push(0);
        }

        let mut buf = Vec::new();
        push_u16(&mut buf, "Старый тест");
        buf.push(1);
        buf.extend_from_slice(&[0u8; 16]);
        push_u16(&mut buf, "{0DD01807-5742-4B5A-8B02-67C1FF5EC765}");
        buf.extend_from_slice(&1u32.to_le_bytes()); // количество тем
        buf.extend_from_slice(&0u32.to_le_bytes()); // id темы
        push_u16(&mut buf, "Общий список заданий");
        push_u16(&mut buf, "Основная тема");
        buf.extend_from_slice(&20u32.to_le_bytes());
        buf.push(1);
        buf.extend_from_slice(&0u32.to_le_bytes()); // настройки
        buf.extend_from_slice(&5u32.to_le_bytes()); // количество вопросов

        // Q1: текстовый вопрос старого формата (лишний байт после case-флага).
        push_common(&mut buf, 7, "Текстовый вопрос");
        push_u16(&mut buf, "сентябрь");
        buf.push(0); // case sensitive
        buf.push(0); // legacy extra byte
        push_tail(&mut buf);

        // Q2: hotspot старого формата — область из четырёх точек.
        push_common(&mut buf, 8, "Область на картинке");
        buf.extend_from_slice(&1u32.to_le_bytes()); // количество областей
        buf.extend_from_slice(&4u32.to_le_bytes()); // количество точек
        for (x, y) in [(139u32, 93u32), (274, 93), (274, 182), (139, 182)] {
            buf.extend_from_slice(&x.to_le_bytes());
            buf.extend_from_slice(&y.to_le_bytes());
        }
        push_tail(&mut buf);

        // Q3: перестановка букв.
        push_common(&mut buf, 9, "Перестановка букв");
        push_u16(&mut buf, "СЕНТЯБРЬ");
        push_tail(&mut buf);

        // Q4: неизвестный тип — должен пропуститься до следующего вопроса.
        push_common(&mut buf, 15, "Неизвестный тип");
        buf.extend_from_slice(&[0xAA; 12]);
        push_tail(&mut buf);

        // Q5: обычный вопрос, чтобы проверить, что Q4 не сломал разбор.
        push_common(&mut buf, 1, "Обычный вопрос");
        buf.extend_from_slice(&2i32.to_le_bytes());
        push_rtf(&mut buf, "да");
        push_rtf(&mut buf, "нет");
        buf.extend_from_slice(&2i32.to_le_bytes());
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes());
        push_tail(&mut buf);
        buf.extend_from_slice(&[0u8; 4]); // хвост файла

        // Версия намеренно не 10.2.0.1: layout должен определиться по границам записей.
        let res = parse_unpacked_v10(&buf, "10.2.0.99".to_string()).unwrap();
        assert_eq!(res.questions_count, 5);
        assert_eq!(res.questions[0].kind, "text_input");
        assert_eq!(res.questions[0].text_answer.as_deref(), Some("сентябрь"));
        assert_eq!(res.questions[0].case_sensitive, Some(false));
        assert_eq!(res.questions[1].kind, "hotspot");
        assert_eq!(
            res.questions[1].hotspot_regions.as_deref(),
            Some(&[[[139, 93], [274, 93], [274, 182], [139, 182]]].map(|points| points.to_vec())[..])
        );
        assert_eq!(res.questions[2].kind, "word_scramble");
        assert_eq!(res.questions[2].text_answer.as_deref(), Some("СЕНТЯБРЬ"));
        assert_eq!(res.questions[3].kind, "unknown_15");
        assert_eq!(res.questions[3].question, "Неизвестный тип");
        assert_eq!(res.questions[4].kind, "single_choice");
        assert_eq!(res.questions[4].options.as_ref().unwrap().len(), 2);
    }
}
