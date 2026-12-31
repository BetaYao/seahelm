//! Text the terminal pane works out from what it shows or is handed: the
//! link under the pointer, and what dropping files types.

/// The URL that covers column `col` of a row, given the row's cells' text
/// (one entry per column; a wide character's spacer is empty). A URL that
/// fills the row to its last column is continued from `next`, the row
/// below, as a soft-wrapped one would be.
pub fn url_at(cells: &[String], col: usize, next: Option<&[String]>) -> Option<String> {
    // The row as text, and for each char the column it came from.
    let mut text = String::new();
    let mut cols = Vec::new();
    for (c, cell) in cells.iter().enumerate() {
        let s = if cell.is_empty() { " " } else { cell.as_str() };
        // A wide character's spacer adds nothing of its own.
        if cell.is_empty() && c > 0 && cells[c - 1].chars().count() == 1 && is_wide(&cells[c - 1]) {
            continue;
        }
        for ch in s.chars() {
            text.push(ch);
            cols.push(c);
        }
    }
    let chars: Vec<char> = text.chars().collect();
    let at = cols.iter().position(|c| *c >= col)?;
    for (start, end) in url_spans(&chars) {
        if start <= at && at < end {
            let mut url: String = chars[start..end].iter().collect();
            // Filled to the edge: the rest is on the next row.
            if end == chars.len() && cols.last().is_some_and(|c| *c + 1 >= cells.len()) {
                if let Some(next) = next {
                    let more: String = next.iter().map(|c| if c.is_empty() { " " } else { c.as_str() }).collect();
                    let more: String = more.chars().take_while(|c| is_url_char(*c)).collect();
                    url.push_str(&more);
                }
            }
            return Some(trim_url(&url));
        }
    }
    None
}

fn is_wide(s: &str) -> bool {
    s.chars().next().is_some_and(|c| {
        let u = c as u32;
        (0x1100..=0x115F).contains(&u) || (0x2E80..=0xA4CF).contains(&u) || (0xAC00..=0xD7A3).contains(&u) || (0xF900..=0xFAFF).contains(&u)
            || (0xFE30..=0xFE4F).contains(&u) || (0xFF00..=0xFF60).contains(&u) || (0xFFE0..=0xFFE6).contains(&u) || (0x1F300..=0x1FAFF).contains(&u)
    })
}

fn is_url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)
}

/// Where `http://`, `https://` and `file://` URLs run in the text.
fn url_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < chars.len() {
        let rest: String = chars[from..].iter().collect();
        let hit = ["https://", "http://", "file://"].iter().filter_map(|s| rest.find(s)).min();
        let Some(byte) = hit else { break };
        let start = from + rest[..byte].chars().count();
        let mut end = start;
        while end < chars.len() && is_url_char(chars[end]) {
            end += 1;
        }
        out.push((start, end));
        from = end.max(start + 1);
    }
    out
}

/// Punctuation that ends a sentence rather than the URL, and a closing
/// bracket the URL never opened.
fn trim_url(url: &str) -> String {
    let mut u = url.to_string();
    while let Some(last) = u.chars().last() {
        let unbalanced = |open: char, close: char| last == close && u.matches(open).count() < u.matches(close).count();
        if ".,;:!?'\"".contains(last) || unbalanced('(', ')') || unbalanced('[', ']') {
            u.pop();
        } else {
            break;
        }
    }
    u
}

/// What dropping `paths` on a pane types: each path escaped for the shell,
/// separated and followed by a space (as Ghostty does, so the next word
/// can follow). Backslash escapes on Unix; double quotes where needed on
/// Windows.
pub fn drop_text(paths: &[std::path::PathBuf], windows: bool) -> String {
    let mut out = String::new();
    for p in paths {
        let s = p.to_string_lossy();
        if windows {
            if s.contains(' ') || s.contains('&') || s.contains('(') || s.contains(')') {
                out.push('"');
                out.push_str(&s);
                out.push('"');
            } else {
                out.push_str(&s);
            }
        } else {
            for ch in s.chars() {
                if " \\'\"()[]{}&;|<>*?$`!#~=".contains(ch) {
                    out.push('\\');
                }
                out.push(ch);
            }
        }
        out.push(' ');
    }
    out
}

/// Clean a raw path-like token: strip prose quotes/brackets/punctuation and
/// any trailing `:line` or `:line:col` suffix.
fn clean_token(raw: &str) -> Option<String> {
    let frame: &[char] = &[
        '"', '\'', '`', '(', ')', '[', ']', '<', '>', '{', '}', ',', ';',
        '（', '）', '【', '】', '《', '》', '「', '」', '『', '』', '“', '”', '‘', '’',
        '，', '。', '、', '；', '：', '！', '？',
    ];
    let mut word = raw.to_string();
    loop {
        let trimmed = word.trim_matches(frame).trim_end_matches(['.', ':']).to_string();
        if trimmed == word {
            break;
        }
        word = trimmed;
    }
    if let Some(rest) = word.strip_prefix("file://") {
        let stripped = if cfg!(windows) {
            rest.strip_prefix('/').unwrap_or(rest)
        } else {
            rest
        };
        word = stripped.to_string();
    }
    // file.rs:12 or file.rs:12:3
    for _ in 0..2 {
        if let Some((head, tail)) = word.rsplit_once(':') {
            if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
                word = head.to_string();
            }
        }
    }
    (!word.is_empty()).then_some(word)
}

fn is_token_break(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '：' | '，' | '。' | '、' | '；' | '！' | '？'
                | '（' | '）' | '【' | '】' | '《' | '》' | '「' | '」' | '『' | '』'
                | '“' | '”' | '‘' | '’'
        )
}

/// Logical characters of a row (skipping wide-character tail spacer cells),
/// along with each character's starting and exclusive ending terminal columns.
struct LogicalRow {
    chars: Vec<char>,
    cols: Vec<usize>,
    ends: Vec<usize>,
}

impl LogicalRow {
    fn from_cells(cells: &[String]) -> Self {
        let mut chars = Vec::new();
        let mut cols = Vec::new();
        let mut ends = Vec::new();
        for (c, cell) in cells.iter().enumerate() {
            if cell.is_empty() && c > 0 && cells[c - 1].chars().count() == 1 && is_wide(&cells[c - 1]) {
                continue;
            }
            let wide = !cell.is_empty() && is_wide(cell);
            let s = if cell.is_empty() { " " } else { cell.as_str() };
            for ch in s.chars() {
                chars.push(ch);
                cols.push(c);
                ends.push(c + if wide { 2 } else { 1 });
            }
        }
        Self { chars, cols, ends }
    }

    fn char_at_col(&self, col: usize) -> Option<usize> {
        self.cols
            .iter()
            .zip(self.ends.iter())
            .position(|(&start, &end)| start <= col && col < end)
    }

    fn last_non_space_token(&self) -> Option<(usize, usize)> {
        let end = self.chars.iter().rposition(|c| !c.is_whitespace())? + 1;
        if is_token_break(self.chars[end - 1]) {
            return None;
        }
        let mut start = end;
        while start > 0 && !is_token_break(self.chars[start - 1]) {
            start -= 1;
        }
        (start < end).then_some((start, end))
    }

    fn first_non_space_token(&self) -> Option<(usize, usize)> {
        let start = self.chars.iter().position(|c| !c.is_whitespace())?;
        if is_token_break(self.chars[start]) {
            return None;
        }
        let mut end = start;
        while end < self.chars.len() && !is_token_break(self.chars[end]) {
            end += 1;
        }
        (start < end).then_some((start, end))
    }
}

/// The path-like word at column `col` of a row (one entry per column, a
/// wide character's spacer empty): the run of non-blank characters around
/// it, without the brackets and quotes prose puts round a path, and without
/// a `:line` or `:line:col` suffix.
#[cfg_attr(not(test), allow(dead_code))]
pub fn token_at(cells: &[String], col: usize) -> Option<String> {
    let row = LogicalRow::from_cells(cells);
    let at = row.char_at_col(col)?;
    if is_token_break(row.chars[at]) {
        return None;
    }
    let mut a = at;
    while a > 0 && !is_token_break(row.chars[a - 1]) {
        a -= 1;
    }
    let mut b = at + 1;
    while b < row.chars.len() && !is_token_break(row.chars[b]) {
        b += 1;
    }
    let word: String = row.chars[a..b].iter().collect();
    clean_token(&word)
}

/// Path-like candidates at `(row, col)` across soft-wrapped or TUI-indented
/// continuation rows (e.g. a long path split over 2–4 rows with optional
/// hanging indent and/or right-side padding). Returns candidates ordered from
/// longest wrapped span down to the single-row token so the caller can match
/// the first one that exists on disk.
pub fn path_candidates_at(rows: &[Vec<String>], row_idx: usize, col: usize) -> Vec<String> {
    const MAX_WRAP_ROWS: usize = 4;
    let Some(clicked_cells) = rows.get(row_idx) else {
        return Vec::new();
    };
    let clicked = LogicalRow::from_cells(clicked_cells);
    let Some(at) = clicked.char_at_col(col) else {
        return Vec::new();
    };
    if is_token_break(clicked.chars[at]) {
        return Vec::new();
    }
    let mut a = at;
    while a > 0 && !is_token_break(clicked.chars[a - 1]) {
        a -= 1;
    }
    let mut b = at + 1;
    while b < clicked.chars.len() && !is_token_break(clicked.chars[b]) {
        b += 1;
    }
    let center: String = clicked.chars[a..b].iter().collect();

    // Collect up to MAX_WRAP_ROWS backward segments when the current segment
    // begins at the first non-whitespace character of its row (soft wrap at
    // col 0 or TUI hanging-indent wrap).
    let mut prefixes: Vec<String> = Vec::new();
    let mut can_back = clicked.chars[..a].iter().all(|c| c.is_whitespace());
    let mut r = row_idx;
    while can_back && r > 0 && prefixes.len() < MAX_WRAP_ROWS {
        r -= 1;
        let prev = LogicalRow::from_cells(&rows[r]);
        let Some((ps, pe)) = prev.last_non_space_token() else {
            break;
        };
        let seg: String = prev.chars[ps..pe].iter().collect();
        prefixes.push(seg);
        can_back = prev.chars[..ps].iter().all(|c| c.is_whitespace());
    }

    // Collect up to MAX_WRAP_ROWS forward segments when the current segment
    // runs to the end of non-whitespace content on its row.
    let mut suffixes: Vec<String> = Vec::new();
    let mut can_fwd = clicked.chars[b..].iter().all(|c| c.is_whitespace());
    let mut r = row_idx;
    while can_fwd && r + 1 < rows.len() && suffixes.len() < MAX_WRAP_ROWS {
        r += 1;
        let next = LogicalRow::from_cells(&rows[r]);
        let Some((ns, ne)) = next.first_non_space_token() else {
            break;
        };
        let seg: String = next.chars[ns..ne].iter().collect();
        suffixes.push(seg);
        can_fwd = next.chars[ne..].iter().all(|c| c.is_whitespace());
    }

    // Emit every contiguous (back, fwd) span containing the clicked row,
    // preferring longer wrapped paths first and falling back to the single row.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for back in 0..=prefixes.len() {
        for fwd in 0..=suffixes.len() {
            spans.push((back, fwd));
        }
    }
    spans.sort_by(|&(b1, f1), &(b2, f2)| (b2 + f2).cmp(&(b1 + f1)).then_with(|| b2.cmp(&b1)));

    let mut out = Vec::new();
    for (back, fwd) in spans {
        let mut combined = String::new();
        for p in prefixes[..back].iter().rev() {
            combined.push_str(p);
        }
        combined.push_str(&center);
        for s in &suffixes[..fwd] {
            combined.push_str(s);
        }
        if let Some(clean) = clean_token(&combined) {
            if !out.contains(&clean) {
                out.push(clean);
            }
        }
    }
    out
}

/// An agent's `::seahelm-suggest:: a | b` line locator.
pub const SUGGEST_MARKER: &str = "::seahelm-suggest::";

/// A row as text, and for each char the columns it covers.
pub struct RowText {
    chars: Vec<char>,
    cols: Vec<usize>,
    ends: Vec<usize>,
}

impl RowText {
    /// From a row's cells: (text, wide) per column; a wide character's
    /// tail is `None`, a blank cell empty text.
    pub fn from_cells<'a>(cells: impl IntoIterator<Item = Option<(&'a str, bool)>>) -> RowText {
        let mut row = RowText { chars: Vec::new(), cols: Vec::new(), ends: Vec::new() };
        for (c, cell) in cells.into_iter().enumerate() {
            let Some((text, wide)) = cell else { continue };
            let text = if text.is_empty() { " " } else { text };
            for ch in text.chars() {
                row.chars.push(ch);
                row.cols.push(c);
                row.ends.push(c + if wide { 2 } else { 1 });
            }
        }
        row
    }

    #[allow(dead_code)]
    pub fn contains_marker(&self) -> bool {
        let m: Vec<char> = SUGGEST_MARKER.chars().collect();
        find(&self.chars, &m, 0).is_some()
    }
}

/// Columns on screen: `row`, from `col`, `width` columns wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

/// The marker and each option of the card on the lowest line that says
/// exactly what the card says: every option in order, one `|` between
/// them, nothing after the last, following a hard wrap up to 3 rows.
/// Anything else (an older line, other options, an option cut by a wrap)
/// gets nothing.
#[cfg_attr(not(test), allow(dead_code))]
pub fn locate_suggestion(options: &[String], rows: &[RowText]) -> Option<(Span, Vec<Span>)> {
    if options.is_empty() || options.iter().any(|o| o.is_empty()) {
        return None;
    }
    let marker: Vec<char> = SUGGEST_MARKER.chars().collect();
    for r in (0..rows.len()).rev() {
        if let Some(at) = find(&rows[r].chars, &marker, 0) {
            let end = past_waiting_tag(&rows[r].chars, at + marker.len());
            if let Some(spans) = place(options, rows, r, end) {
                return Some((span(&rows[r], r, at, end), spans));
            }
        }
    }
    None
}

/// Like [`locate_suggestion`], but also follows options that soft-wrap or
/// word-wrap across continuation rows (including TUI hanging indentation),
/// returning one or more [`Span`] segments per option so every wrapped piece
/// underlines, highlights, and clicks as a single option.
pub fn locate_suggestion_wrapped(options: &[String], rows: &[RowText]) -> Option<(Span, Vec<Vec<Span>>)> {
    if options.is_empty() || options.iter().any(|o| o.is_empty()) {
        return None;
    }
    let marker: Vec<char> = SUGGEST_MARKER.chars().collect();
    for r in (0..rows.len()).rev() {
        if let Some(at) = find(&rows[r].chars, &marker, 0) {
            let end = past_waiting_tag(&rows[r].chars, at + marker.len());
            if let Some(spans) = place_wrapped(options, rows, r, end) {
                return Some((span(&rows[r], r, at, end), spans));
            }
        }
    }
    None
}

fn place_wrapped(options: &[String], rows: &[RowText], marker_row: usize, after: usize) -> Option<Vec<Vec<Span>>> {
    let last = (marker_row + 6).min(rows.len() - 1);
    let (mut row, mut cursor) = (marker_row, after);
    let mut all_spans = Vec::with_capacity(options.len());

    for (i, option) in options.iter().enumerate() {
        let want_bars = usize::from(i > 0);
        let mut seen_bars = 0usize;

        // Skip whitespace and `|` separators, stepping across line breaks.
        loop {
            let line = &rows[row].chars;
            while cursor < line.len() {
                let ch = line[cursor];
                if ch.is_whitespace() {
                    cursor += 1;
                } else if ch == '|' {
                    seen_bars += 1;
                    cursor += 1;
                } else {
                    break;
                }
            }
            if cursor < line.len() {
                break;
            }
            if seen_bars > want_bars || row >= last {
                return None;
            }
            row += 1;
            cursor = 0;
        }
        if seen_bars != want_bars {
            return None;
        }

        // Match the option characters across one or more wrapped rows.
        let opt: Vec<char> = option.chars().collect();
        let mut matched = 0usize;
        let mut segs = Vec::new();
        while matched < opt.len() {
            let line = &rows[row].chars;
            if matched > 0 {
                // Skip leading TUI indentation on continuation rows.
                while cursor < line.len() && line[cursor].is_whitespace() {
                    cursor += 1;
                }
                // A space in the option may have become the line break.
                if cursor < line.len() && opt[matched] == ' ' && line[cursor] != ' ' {
                    matched += 1;
                    if matched == opt.len() {
                        break;
                    }
                }
            }
            let row_end = line.iter().rposition(|c| !c.is_whitespace()).map_or(0, |p| p + 1);
            if cursor >= row_end {
                return None;
            }
            let seg_start = cursor;
            while cursor < row_end && matched < opt.len() && line[cursor] == opt[matched] {
                cursor += 1;
                matched += 1;
            }
            if cursor == seg_start {
                return None;
            }
            segs.push(span(&rows[row], row, seg_start, cursor));
            if matched == opt.len() {
                break;
            }
            // Must have reached the end of visible text on this row to continue wrapping.
            if cursor < row_end || row >= last {
                return None;
            }
            row += 1;
            cursor = 0;
        }
        all_spans.push(segs);
    }

    rows[row].chars[cursor..].iter().all(|c| c.is_whitespace()).then_some(all_spans)
}

/// Where the marker ends, past a `[waiting]` tag right after it (a turn
/// that waits on the user; dimmed with the marker).
fn past_waiting_tag(line: &[char], after: usize) -> usize {
    let start = (after..line.len()).find(|&i| !line[i].is_whitespace()).unwrap_or(line.len());
    let tag: Vec<char> = "[waiting]".chars().collect();
    let candidate: String = line.get(start..start + tag.len()).map(|s| s.iter().collect()).unwrap_or_default();
    if candidate.eq_ignore_ascii_case("[waiting]") { start + tag.len() } else { after }
}

#[cfg_attr(not(test), allow(dead_code))]
fn place(options: &[String], rows: &[RowText], marker_row: usize, after: usize) -> Option<Vec<Span>> {
    let last = (marker_row + 3).min(rows.len() - 1);
    let (mut row, mut cursor) = (marker_row, after);
    let mut spans = Vec::new();
    for (i, option) in options.iter().enumerate() {
        let want = usize::from(i > 0);
        let option: Vec<char> = option.chars().collect();
        let mut seen = 0;
        loop {
            let line = &rows[row].chars;
            if let Some(hit) = find(line, &option, cursor) {
                if bars(&line[cursor..hit]).is_some_and(|g| seen + g == want) {
                    spans.push(span(&rows[row], row, hit, hit + option.len()));
                    cursor = hit + option.len();
                    break;
                }
            }
            let gap = bars(&line[cursor.min(line.len())..])?;
            if seen + gap > want || row >= last {
                return None;
            }
            seen += gap;
            row += 1;
            cursor = 0;
        }
    }
    rows[row].chars[cursor..].iter().all(|c| c.is_whitespace()).then_some(spans)
}

fn span(row: &RowText, r: usize, from: usize, to: usize) -> Span {
    Span { row: r, col: row.cols[from], width: row.ends[to - 1] - row.cols[from] }
}

/// How many `|` a stretch of separator holds; None if it holds anything else.
#[cfg_attr(not(test), allow(dead_code))]
fn bars(s: &[char]) -> Option<usize> {
    s.iter().all(|c| c.is_whitespace() || *c == '|').then(|| s.iter().filter(|c| **c == '|').count())
}

fn find(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()] == *needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(lines: &[&str]) -> Vec<RowText> {
        lines
            .iter()
            .map(|l| {
                let mut cells = Vec::new();
                for ch in l.chars() {
                    let wide = ch as u32 >= 0x2E80;
                    cells.push(Some((ch.to_string(), wide)));
                    if wide {
                        cells.push(None);
                    }
                }
                RowText::from_cells(cells.iter().map(|c| c.as_ref().map(|(t, w)| (t.as_str(), *w))))
            })
            .collect()
    }

    fn opts(o: &[&str]) -> Vec<String> {
        o.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_word_under_the_pointer_is_a_path_without_its_frame() {
        let cells = |s: &str| s.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        let row = cells("see (src/main.rs:12:3), then `docs/a.md`.");
        assert_eq!(token_at(&row, 8).as_deref(), Some("src/main.rs"));
        assert_eq!(token_at(&row, 30).as_deref(), Some("docs/a.md"));
        assert_eq!(token_at(&row, 3), None, "a blank");
    }

    #[test]
    fn a_suggest_line_is_found_in_columns_on_the_lowest_match() {
        let r = rows(&["  ::seahelm-suggest:: old | other", "", "  ::seahelm-suggest:: 做原型 | Ship it", ""]);
        let (marker, spans) = locate_suggestion(&opts(&["做原型", "Ship it"]), &r).unwrap();
        assert_eq!(marker, Span { row: 2, col: 2, width: 19 });
        assert_eq!(spans, vec![Span { row: 2, col: 22, width: 6 }, Span { row: 2, col: 31, width: 7 }]);
    }

    #[test]
    fn a_waiting_tag_is_dimmed_with_the_marker() {
        let r = rows(&["::seahelm-suggest:: [waiting] approve | hold off"]);
        let (marker, spans) = locate_suggestion(&opts(&["approve", "hold off"]), &r).unwrap();
        assert_eq!(marker, Span { row: 0, col: 0, width: 29 });
        assert_eq!(spans[0], Span { row: 0, col: 30, width: 7 });
    }

    #[test]
    fn a_wrapped_suggest_line_is_followed() {
        let r = rows(&["::seahelm-suggest:: merge it |", "  run the tests"]);
        let (_, spans) = locate_suggestion(&opts(&["merge it", "run the tests"]), &r).unwrap();
        assert_eq!(spans, vec![Span { row: 0, col: 20, width: 8 }, Span { row: 1, col: 2, width: 13 }]);

        let cjk = rows(&[
            "::seahelm-suggest:: 生成正式的单页报价单（HTML + 手机长图） | 再精简成 150 字微信极简版 |",
            "把联名报价方案归档到 hq 仓库",
        ]);
        let (marker, spans) = locate_suggestion(
            &opts(&[
                "生成正式的单页报价单（HTML + 手机长图）",
                "再精简成 150 字微信极简版",
                "把联名报价方案归档到 hq 仓库",
            ]),
            &cjk,
        )
        .unwrap();
        assert_eq!(marker, Span { row: 0, col: 0, width: 19 });
        assert_eq!(spans.len(), 3);
        assert_eq!((spans[0].row, spans[1].row, spans[2].row), (0, 0, 1));
    }

    #[test]
    fn wrapped_suggestions_match_mid_option_and_indented_lines() {
        // agy cli 2-line indented output (no mid-option break).
        let indented = rows(&[
            "  ::seahelm-suggest:: 重启本地 Windows GPUI 让最新改动生效 | 把本轮所有未提交改动建分支提 PR 跑全平台 CI |",
            "  查看当前 git status 汇总全部改动文件",
        ]);
        let (marker, segs) = locate_suggestion_wrapped(
            &opts(&[
                "重启本地 Windows GPUI 让最新改动生效",
                "把本轮所有未提交改动建分支提 PR 跑全平台 CI",
                "查看当前 git status 汇总全部改动文件",
            ]),
            &indented,
        )
        .unwrap();
        assert_eq!(marker, Span { row: 0, col: 2, width: 19 });
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0].len(), 1);
        assert_eq!(segs[1].len(), 1);
        assert_eq!(segs[2].len(), 1);
        assert_eq!(segs[2][0].row, 1);

        // agy cli 3-line output where options 2 and 3 wrap mid-option across rows.
        let mid_wrap = rows(&[
            "::seahelm-suggest:: 把 #2810 指派给 james | 把 #2810",
            "指派给海港 | 回到刚才的侧边栏两处改动，建 Issue 并提",
            "PR 合并到 dev",
        ]);
        let (_, segs2) = locate_suggestion_wrapped(
            &opts(&[
                "把 #2810 指派给 james",
                "把 #2810 指派给海港",
                "回到刚才的侧边栏两处改动，建 Issue 并提 PR 合并到 dev",
            ]),
            &mid_wrap,
        )
        .unwrap();
        assert_eq!(segs2.len(), 3);
        assert_eq!(segs2[0].len(), 1);
        assert_eq!(segs2[1].len(), 2);
        assert_eq!((segs2[1][0].row, segs2[1][1].row), (0, 1));
        assert_eq!(segs2[2].len(), 2);
        assert_eq!((segs2[2][0].row, segs2[2][1].row), (1, 2));
    }

    #[test]
    fn a_line_that_differs_from_the_card_gets_nothing() {
        for line in ["::seahelm-suggest:: a | b | c", "::seahelm-suggest:: b | a", "::seahelm-suggest:: a b", "::seahelm-suggest:: x a | b", "::seahelm-suggest:: a || b", "a | b"] {
            assert!(locate_suggestion(&opts(&["a", "b"]), &rows(&[line])).is_none(), "{line}");
        }
        assert!(locate_suggestion(&opts(&["merge it"]), &rows(&["::seahelm-suggest:: mer", "ge it"])).is_none());
    }
    use std::path::PathBuf;

    fn cells(s: &str) -> Vec<String> {
        s.chars().map(|c| if c == ' ' { String::new() } else { c.to_string() }).collect()
    }

    #[test]
    fn finds_the_url_under_a_column() {
        let row = cells("see https://example.com/a?b=1, then more");
        assert_eq!(url_at(&row, 10, None).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(url_at(&row, 1, None), None);
        assert_eq!(url_at(&row, 35, None), None);
    }

    #[test]
    fn trims_sentence_punctuation_and_unopened_brackets() {
        let row = cells("(docs at https://x.dev/p_(1)).");
        assert_eq!(url_at(&row, 12, None).as_deref(), Some("https://x.dev/p_(1)"));
    }

    #[test]
    fn a_url_at_the_edge_continues_on_the_next_row() {
        let row = cells("go https://example.com/long/pa");
        let next = cells("th/to/page and more");
        assert_eq!(url_at(&row, 5, Some(&next)).as_deref(), Some("https://example.com/long/path/to/page"));
    }

    #[test]
    fn wide_characters_keep_columns_aligned() {
        // "链接" takes four columns: two cells and their spacers.
        let mut row: Vec<String> = vec!["链".into(), String::new(), "接".into(), String::new(), String::new()];
        row.extend(cells("http://a.b/c"));
        assert_eq!(url_at(&row, 6, None).as_deref(), Some("http://a.b/c"));
    }

    fn wide_cells(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        for ch in s.chars() {
            if ch == ' ' {
                out.push(String::new());
            } else {
                let s = ch.to_string();
                let wide = is_wide(&s);
                out.push(s);
                if wide {
                    out.push(String::new());
                }
            }
        }
        out
    }

    #[test]
    fn wrapped_paths_join_across_indented_rows_and_cjk() {
        let grid = vec![
            wide_cells("推荐直接切片（一盘打完）：ProArt_GR1X_SKADIS_Mount   "),
            wide_cells("/00_Bambu_A1_Full_Plate_All_Parts.stl (180.2 mm)      "),
            wide_cells("  顶部防脱快拆卡扣（可选）：ProArt_GR1X_SKADIS_M      "),
            wide_cells("  ount/03_ProArt_GR1X_Top_Safety_Clip_Optional.s      "),
            wide_cells("  tl (77.2 mm)                                        "),
            wide_cells("  完整打印参数与安装文档：ProArt_GR1X_SKADIS_Mou      "),
            wide_cells("  nt/README_打印与安装指南.md                         "),
        ];

        // 2-row col-0 wrap, clicked on row 0 or row 1.
        assert!(path_candidates_at(&grid, 0, 30).contains(&"ProArt_GR1X_SKADIS_Mount/00_Bambu_A1_Full_Plate_All_Parts.stl".to_string()));
        assert!(path_candidates_at(&grid, 1, 5).contains(&"ProArt_GR1X_SKADIS_Mount/00_Bambu_A1_Full_Plate_All_Parts.stl".to_string()));

        // 3-row TUI hanging-indent wrap, clicked on row 2, 3, or 4.
        let want3 = "ProArt_GR1X_SKADIS_Mount/03_ProArt_GR1X_Top_Safety_Clip_Optional.stl".to_string();
        assert!(path_candidates_at(&grid, 2, 32).contains(&want3));
        assert!(path_candidates_at(&grid, 3, 10).contains(&want3));
        assert!(path_candidates_at(&grid, 4, 2).contains(&want3));

        // 2-row wrap with CJK filename + full-width colon delimiter, clicked on CJK char.
        let want_cjk = "ProArt_GR1X_SKADIS_Mount/README_打印与安装指南.md".to_string();
        assert!(path_candidates_at(&grid, 5, 30).contains(&want_cjk));
        assert!(path_candidates_at(&grid, 6, 15).contains(&want_cjk));
    }

    #[test]
    fn dropped_paths_are_escaped_for_the_shell() {
        let p = vec![PathBuf::from("/tmp/my file (1).png"), PathBuf::from("/tmp/a.txt")];
        assert_eq!(drop_text(&p, false), "/tmp/my\\ file\\ \\(1\\).png /tmp/a.txt ");
        let w = vec![PathBuf::from(r"C:\Users\me\My File.txt"), PathBuf::from(r"C:\a.txt")];
        assert_eq!(drop_text(&w, true), "\"C:\\Users\\me\\My File.txt\" C:\\a.txt ");
    }
}
