//! SRT, WebVTT and ASS/SSA to cues, cues to WebVTT.

/// Bounds on what a subtitle file may hold.
pub const MAX_BYTES: usize = 5 << 20;
pub const MAX_CUES: usize = 20_000;

/// One timed piece of text, in milliseconds. Text may carry WebVTT
/// inline tags; lines are separated by `\n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    /// WebVTT cue settings (`line:...`, `position:...`), without a
    /// leading space. Empty for the renderer's default bottom-center box.
    pub settings: String,
}

/// Why a file is not a readable subtitle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "subtitle: unreadable: {}", self.0)
    }
}

impl std::error::Error for ParseError {}

/// Detects the format by content and returns the cues in file order; a
/// file without one cue is an error.
pub fn parse(data: &[u8]) -> Result<Vec<Cue>, ParseError> {
    if data.len() > MAX_BYTES {
        return Err(ParseError(format!("larger than {MAX_BYTES} bytes")));
    }
    let text = decode_text(data).replace("\r\n", "\n").replace('\r', "\n");
    let head = text.trim();
    let cues = if head.starts_with("WEBVTT") {
        parse_timed(&text, true)
    } else if head.to_lowercase().contains("[events]") || head.contains("\nDialogue:") || head.starts_with("Dialogue:")
    {
        parse_ass(&text)
    } else {
        parse_timed(&text, false)
    };
    if cues.is_empty() {
        return Err(ParseError("no cues".into()));
    }
    Ok(cues)
}

/// SRT and WebVTT in one line-based state machine, tolerant of missing
/// blank lines, dot or comma milliseconds, missing hours and stray index
/// lines.
fn parse_timed(text: &str, vtt: bool) -> Vec<Cue> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut cur: Option<Cue> = None;
    let mut buf: Vec<&str> = Vec::new();
    let flush = |cur: &mut Option<Cue>, buf: &mut Vec<&str>, out: &mut Vec<Cue>| {
        if let Some(mut c) = cur.take() {
            c.text = clean_text(&buf.join("\n"), vtt);
            if !c.text.is_empty() && out.len() < MAX_CUES {
                out.push(c);
            }
        }
        buf.clear();
    };
    let mut skip_block = false;
    for i in 0..lines.len() {
        let line = lines[i].trim();
        if i == 0 && vtt {
            continue;
        }
        if line.is_empty() {
            flush(&mut cur, &mut buf, &mut out);
            skip_block = false;
            continue;
        }
        if skip_block {
            continue;
        }
        if let Some((start, end, settings)) = parse_timing_full(line) {
            flush(&mut cur, &mut buf, &mut out);
            cur = Some(Cue { start_ms: start, end_ms: end.max(start), text: String::new(), settings });
            continue;
        }
        // A line right before a timing line is a cue identifier.
        if i + 1 < lines.len() && parse_timing(lines[i + 1].trim()).is_some() {
            continue;
        }
        if cur.is_none() {
            if vtt && (line.starts_with("NOTE") || line.starts_with("STYLE") || line.starts_with("REGION")) {
                skip_block = true;
            }
            continue;
        }
        buf.push(line);
    }
    flush(&mut cur, &mut buf, &mut out);
    out
}

/// `start --> end [settings]`.
fn parse_timing(line: &str) -> Option<(i64, i64)> {
    let (a, b) = line.split_once("-->")?;
    let start = parse_clock(a.trim());
    let end = parse_clock(b.split_whitespace().next()?);
    Some((start?, end?))
}

/// `start --> end [settings]`, keeping the cue settings when they are
/// single-line and free of control characters.
fn parse_timing_full(line: &str) -> Option<(i64, i64, String)> {
    let (a, b) = line.split_once("-->")?;
    let start = parse_clock(a.trim())?;
    let rest = b.trim_start();
    let end_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let end = parse_clock(&rest[..end_len])?;
    let settings = rest[end_len..].trim();
    let settings = if settings.is_empty() || settings.chars().any(|c| c.is_control()) {
        String::new()
    } else {
        settings.to_string()
    };
    Some((start, end, settings))
}

/// `[hh:]mm:ss[.,]fff` (1-3 fraction digits), in milliseconds.
fn parse_clock(s: &str) -> Option<i64> {
    let s = s.replacen(',', ".", 1);
    let (main, frac) = s.split_once('.').unwrap_or((&s, ""));
    let parts: Vec<&str> = main.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 || frac.len() > 3 {
        return None;
    }
    let mut total: i64 = 0;
    for p in parts {
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        total = total * 60 + go_atoi(p)?;
    }
    let mut ms = 0;
    if !frac.is_empty() {
        ms = go_atoi(frac)?;
        for _ in frac.len()..3 {
            ms *= 10;
        }
    }
    if total > 100 * 3600 {
        return None;
    }
    Some(total * 1000 + ms)
}

/// `strconv.Atoi` on short input: an optional sign, then digits; a
/// negative value is refused by the callers.
fn go_atoi(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('+').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Drops formatting browsers do not understand and empty lines.
fn clean_text(s: &str, vtt: bool) -> String {
    let s = if vtt { s.to_string() } else { strip_braces(&strip_tag(s, "font")) };
    s.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

fn strip_tag(s: &str, tag: &str) -> String {
    let b = s.as_bytes();
    let lower = s.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' {
            let mut rest = &lb[i + 1..];
            if rest.first() == Some(&b'/') {
                rest = &rest[1..];
            }
            let t = tag.as_bytes();
            if rest.starts_with(t)
                && (rest.len() == t.len() || rest[t.len()] == b'>' || rest[t.len()] == b' ')
                && let Some(end) = b[i..].iter().position(|&c| c == b'>')
            {
                i += end + 1;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_braces(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{'
            && let Some(end) = b[i..].iter().position(|&c| c == b'}')
            && end > 0
            && b[i..i + end].contains(&b'\\')
        {
            i += end + 1;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `[Events]` section of ASS/SSA: `Dialogue:` lines laid out by the
/// section's `Format:` line.
fn parse_ass(text: &str) -> Vec<Cue> {
    #[derive(Clone, Default)]
    struct Style {
        alignment: i64,
        bold: bool,
        italic: bool,
        margin_v: f64,
    }

    fn truthy(v: &str) -> bool {
        v.trim() != "0"
    }

    fn pct(part: f64, whole: f64) -> Option<f64> {
        if !(part.is_finite() && whole.is_finite()) || whole <= 0.0 {
            return None;
        }
        Some((part / whole * 100.0).clamp(0.0, 100.0))
    }

    fn number(v: f64) -> String {
        let mut s = format!("{v:.3}");
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        s
    }

    fn pos_override(raw: &str) -> Option<(f64, f64)> {
        for marker in ["\\pos(", "\\move("] {
            if let Some(at) = raw.find(marker) {
                let rest = &raw[at + marker.len()..];
                if let Some(close) = rest.find(')') {
                    let mut parts = rest[..close].split(',').map(|x| x.trim().parse::<f64>().ok());
                    if let (Some(Some(x)), Some(Some(y))) = (parts.next(), parts.next()) {
                        return Some((x, y));
                    }
                }
            }
        }
        None
    }

    fn an_override(raw: &str) -> Option<i64> {
        let at = raw.find("\\an")?;
        raw[at + 3..].chars().next()?.to_digit(10).map(|n| n as i64)
    }

    fn settings_for(raw: &str, style: &Style, play_x: f64, play_y: f64) -> String {
        let align = an_override(raw).filter(|n| (1..=9).contains(n)).unwrap_or(if style.alignment == 0 {
            2
        } else {
            style.alignment
        });
        let mut out: Vec<String> = Vec::new();
        if let Some((x, y)) = pos_override(raw) {
            if let Some(y) = pct(y, play_y) {
                out.push(format!("line:{}%", number(y)));
            }
            if let Some(x) = pct(x, play_x) {
                out.push(format!("position:{}%", number(x)));
            }
            out.push("align:center".into());
            return out.join(" ");
        }
        // ASS' alignment is a numpad: 7/8/9 top, 4/5/6 middle,
        // 1/2/3 bottom; 1/4/7 left, 2/5/8 center, 3/6/9 right.
        let margin = pct(style.margin_v, play_y).unwrap_or(0.0);
        match (align - 1) / 3 {
            0 if margin > 6.0 => out.push(format!("line:{}%", number(100.0 - margin))),
            1 => out.push("line:50%".into()),
            2 => out.push(format!("line:{}%", number(margin.max(2.0)))),
            _ => {}
        }
        match (align - 1) % 3 {
            0 => {
                out.push("align:start".into());
                out.push("position:10%".into());
            }
            2 => {
                out.push("align:end".into());
                out.push("position:90%".into());
            }
            _ => {}
        }
        out.join(" ")
    }

    let mut out = Vec::new();
    let mut fields: Vec<String> =
        ["layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    let mut style_fields: Vec<String> = Vec::new();
    let mut styles: std::collections::HashMap<String, Style> = std::collections::HashMap::new();
    let (mut in_events, mut in_styles) = (false, false);
    let (mut play_x, mut play_y) = (384.0, 288.0);
    for raw in text.split('\n') {
        let line = raw.trim();
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[events]");
            in_styles = line.to_ascii_lowercase().starts_with("[v4+");
            continue;
        }
        if let Some(v) = line.strip_prefix("PlayResX:").or_else(|| line.strip_prefix("PlayResX:")) {
            play_x = v.trim().parse().unwrap_or(play_x);
            continue;
        }
        if let Some(v) = line.strip_prefix("PlayResY:").or_else(|| line.strip_prefix("PlayResY:")) {
            play_y = v.trim().parse().unwrap_or(play_y);
            continue;
        }
        if in_styles && line.to_ascii_lowercase().starts_with("format:") {
            style_fields = line[7..].split(',').map(|x| x.trim().to_lowercase()).collect();
            continue;
        }
        if in_styles && line.to_ascii_lowercase().starts_with("style:") && !style_fields.is_empty() {
            let body = &line[6..];
            let parts: Vec<&str> = body.trim().splitn(style_fields.len(), ',').collect();
            if parts.len() != style_fields.len() {
                continue;
            }
            let mut name = "";
            let mut st = Style { alignment: 2, ..Style::default() };
            for (i, f) in style_fields.iter().enumerate() {
                match f.as_str() {
                    "name" => name = parts[i].trim(),
                    "alignment" => st.alignment = parts[i].trim().parse().unwrap_or(2),
                    "bold" => st.bold = truthy(parts[i]),
                    "italic" => st.italic = truthy(parts[i]),
                    "marginv" => st.margin_v = parts[i].trim().parse().unwrap_or(0.0),
                    _ => {}
                }
            }
            if !name.is_empty() {
                styles.insert(name.to_ascii_lowercase(), st);
            }
            continue;
        }
        if in_events && let Some(f) = line.strip_prefix("Format:") {
            fields = f.split(',').map(|x| x.trim().to_lowercase()).collect();
            continue;
        }
        let Some(body) = line.strip_prefix("Dialogue:") else { continue };
        if out.len() >= MAX_CUES {
            continue;
        }
        let parts: Vec<&str> = body.trim().splitn(fields.len(), ',').collect();
        if parts.len() != fields.len() {
            continue;
        }
        let (mut start, mut end, mut text, mut style_name) = (None, None, "", "");
        for (i, f) in fields.iter().enumerate() {
            match f.as_str() {
                "start" => start = parse_clock(parts[i].trim()),
                "end" => end = parse_clock(parts[i].trim()),
                "text" => text = parts[i],
                "style" => style_name = parts[i].trim(),
                _ => {}
            }
        }
        let (Some(start), Some(end)) = (start, end) else { continue };
        let style = styles.get(&style_name.to_ascii_lowercase()).cloned().unwrap_or_default();
        let mut t = ass_text(text);
        if !t.is_empty() {
            if style.italic {
                t = format!("<i>{t}</i>");
            }
            if style.bold {
                t = format!("<b>{t}</b>");
            }
            let settings = settings_for(text, &style, play_x, play_y);
            out.push(Cue { start_ms: start, end_ms: end.max(start), text: t, settings });
        }
    }
    out
}

fn ass_text(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut drawing = false;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' {
            let end = b[i..].iter().position(|&c| c == b'}').unwrap_or(b.len() - i - 1);
            let block = &b[i..i + end + 1];
            if let Some(idx) = block.windows(2).position(|w| w == b"\\p")
                && idx + 2 < block.len()
            {
                // `\p1` starts drawing mode, but `\pos(...)` and the
                // other positioning tags begin with the same two bytes.
                // Only a digit is the drawing command.
                let mode = block[idx + 2];
                if mode.is_ascii_digit() {
                    drawing = mode != b'0';
                }
            }
            i += end + 1;
            continue;
        }
        if b[i] == b'\\' && i + 1 < b.len() && matches!(b[i + 1], b'N' | b'n' | b'h') {
            if !drawing {
                out.push(if b[i + 1] == b'h' { b' ' } else { b'\n' });
            }
            i += 2;
            continue;
        }
        if !drawing {
            out.push(b[i]);
        }
        i += 1;
    }
    clean_text(&String::from_utf8_lossy(&out), true)
}

/// Renders cues as WebVTT; `&` and `-->` in text are escaped so a cue
/// can never break the file's structure.
pub fn webvtt(cues: &[Cue]) -> Vec<u8> {
    let mut b = String::from("WEBVTT\n\n");
    for c in cues {
        if c.settings.is_empty() {
            b.push_str(&format!("{} --> {}\n", clock(c.start_ms), clock(c.end_ms)));
        } else {
            b.push_str(&format!("{} --> {} {}\n", clock(c.start_ms), clock(c.end_ms), c.settings));
        }
        let text = c.text.replace('&', "&amp;").replace("-->", "--&gt;");
        let lines: Vec<&str> = text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect();
        b.push_str(&lines.join("\n"));
        b.push_str("\n\n");
    }
    b.into_bytes()
}

fn clock(ms: i64) -> String {
    let ms = ms.max(0);
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// A WebVTT file whose cue times belong to a transcode session that
/// starts `offset_ms` into the source: cues ending before the seek go,
/// later cues move back by the offset, and a cue spanning it starts at
/// zero. Cue identifiers, settings and text are preserved; only the
/// timing line is rewritten. `offset_ms` zero or negative returns the
/// input unchanged.
pub fn shift_webvtt(text: &str, offset_ms: i64) -> String {
    if offset_ms <= 0 {
        return text.to_string();
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(at) = lines.iter().position(|line| line.contains("-->")) else {
            blocks.push(block.to_string());
            continue;
        };
        let Some((start, end, settings)) = timing_parts(lines[at]) else {
            blocks.push(block.to_string());
            continue;
        };
        if end <= offset_ms {
            continue;
        }
        let shifted_start = (start - offset_ms).max(0);
        let shifted_end = end - offset_ms;
        let timing = format!("{} --> {}{}", clock(shifted_start), clock(shifted_end), settings);
        let mut lines = lines;
        lines[at] = &timing;
        blocks.push(lines.join("\n"));
    }
    let mut out = blocks.join("\n\n");
    if normalized.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// The pieces of a WebVTT timing line: start, end and the settings
/// suffix (including its leading whitespace).
fn timing_parts(line: &str) -> Option<(i64, i64, &str)> {
    let (start_raw, rest) = line.split_once("-->")?;
    let start = parse_clock(start_raw.trim())?;
    let rest = rest.trim_start();
    let end_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let end = parse_clock(&rest[..end_len])?;
    Some((start, end, &rest[end_len..]))
}

/// Windows-1252's 0x80-0x9F (the rest is Latin-1).
const CP1252: [char; 32] = [
    '€', '\u{FFFD}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{FFFD}', 'Ž', '\u{FFFD}', '\u{FFFD}',
    '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{FFFD}', 'ž', 'Ÿ',
];

/// UTF-8: a UTF-8 BOM is dropped, UTF-16 with a BOM decoded, valid
/// UTF-8 passes and anything else reads as Windows-1252.
pub fn decode_text(b: &[u8]) -> String {
    let b = if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        rest
    } else if b.len() >= 2 && ((b[0] == 0xFF && b[1] == 0xFE) || (b[0] == 0xFE && b[1] == 0xFF)) {
        let le = b[0] == 0xFF;
        let units: Vec<u16> = b[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) })
            .collect();
        return char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect();
    } else {
        b
    };
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => {
            b.iter().map(|&c| if (0x80..0xA0).contains(&c) { CP1252[(c - 0x80) as usize] } else { c as char }).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_vtt_and_ass() {
        let srt = b"1\r\n00:00:01,000 --> 00:00:02,500\r\n<font color=\"red\">Hello</font> {\\an8}there\r\n\r\n2\r\n00:03.5 --> 00:04\r\nA & B --> C\r\n";
        let cues = parse(srt).unwrap();
        assert_eq!(cues[0], Cue { start_ms: 1000, end_ms: 2500, text: "Hello there".into(), settings: String::new() });
        assert_eq!((cues[1].start_ms, cues[1].end_ms), (3500, 4000));
        let out = String::from_utf8(webvtt(&cues)).unwrap();
        assert_eq!(
            out,
            "WEBVTT\n\n00:00:01.000 --> 00:00:02.500\nHello there\n\n00:00:03.500 --> 00:00:04.000\nA &amp; B --&gt; C\n\n"
        );
        let vtt = b"WEBVTT\n\nNOTE skip\nthis\n\nid1\n00:00:05.000 --> 00:00:06.000 align:start\n<i>Hi</i>\n";
        assert_eq!(parse(vtt).unwrap()[0].text, "<i>Hi</i>");
        let ass = b"[Script Info]\nTitle: x\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,{\\i1}One\\NTwo, three\nDialogue: 0,0:00:03.00,0:00:04.00,Default,{\\p1}m 0 0 l 1 1{\\p0}\n";
        let cues = parse(ass).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "One\nTwo, three");
    }

    #[test]
    fn ass_styles_and_positions_become_vtt_settings() {
        let ass = br#"[Script Info]
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, Strikeout, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Main,Arial,20,0,0,0,0,-1,-1,0,0,100,100,0,0,1,2,1,2,40,40,15,1
Style: Sign,Arial,20,0,0,0,0,0,0,0,0,100,100,0,0,1,2,1,8,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Text
Dialogue: 0,0:00:01.00,0:00:02.00,Main,falando
Dialogue: 0,0:00:01.00,0:00:02.00,Sign,{\pos(320,36)}placa
"#;
        let cues = parse(ass).unwrap();
        assert_eq!(cues[0].text, "<b><i>falando</i></b>");
        assert_eq!(cues[0].settings, "");
        assert_eq!(cues[1].settings, "line:10% position:50% align:center");
        let out = String::from_utf8(webvtt(&cues)).unwrap();
        assert!(out.contains("00:00:01.000 --> 00:00:02.000 line:10% position:50% align:center\nplaca"), "{out}");
    }

    #[test]
    fn hostile_input_is_refused() {
        assert!(parse(b"").is_err());
        assert!(parse(b"just text").is_err());
        assert!(parse(&vec![b'a'; MAX_BYTES + 1]).is_err());
        assert!(parse(b"00:00:01,000 --> 99999:00:00,000\nx").is_err());
        let _ = parse(b"[Events]\nDialogue: {{{{\\p");
        let _ = parse(b"{\\");
    }

    #[test]
    fn encodings() {
        assert_eq!(decode_text(&[0xEF, 0xBB, 0xBF, b'a']), "a");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode_text(&[0xE9, 0x80]), "é€");
    }

    #[test]
    fn shift_webvtt_moves_session_cues_to_zero() {
        let raw = "WEBVTT\n\nintro\n00:00:01.000 --> 00:00:03.000\nantes\n\n00:00:08.000 --> 00:00:11.000 line:80%\natravessa\n\n00:00:20.000 --> 00:00:22.000\ndepois\n";
        assert_eq!(
            shift_webvtt(raw, 9_000),
            "WEBVTT\n\n00:00:00.000 --> 00:00:02.000 line:80%\natravessa\n\n00:00:11.000 --> 00:00:13.000\ndepois\n"
        );
    }

    #[test]
    fn shift_webvtt_zero_keeps_the_file() {
        let raw = "WEBVTT\n\n00:01.000 --> 00:02.000\nolá\n";
        assert_eq!(shift_webvtt(raw, 0), raw);
    }
}
