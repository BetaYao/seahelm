//! What whisper is told before it listens: a line in the user's language
//! and the words this fleet uses, so "seahelm", a worktree's name or "PR"
//! come out spelled as they are and Chinese comes out simplified. whisper
//! reads at most 224 tokens of it; this stays well under.

/// Words anyone driving coding agents says, whatever the project.
const COMMON: &[&str] = &["Claude Code", "Codex", "worktree", "pane", "PR", "commit", "push", "merge", "rebase", "CI", "README", "TODO"];

/// The most characters of names to pass on.
const MAX_TERMS_CHARS: usize = 220;

/// The prompt for `lang` (`zh`, `en`, …; None when unknown) and the fleet's
/// `terms`, the most relevant first.
pub fn initial_prompt(lang: Option<&str>, terms: &[String]) -> String {
    let zh = lang.is_some_and(|l| l.starts_with("zh"));
    let lead = if zh { "以下是对编程助手说的话，普通话夹杂英文术语，用简体中文书写。" } else { "Spoken instructions to a coding agent." };
    let mut words: Vec<&str> = Vec::new();
    let mut chars = 0;
    for t in terms.iter().map(String::as_str).chain(COMMON.iter().copied()) {
        let t = t.trim();
        if t.is_empty() || words.iter().any(|w| w.eq_ignore_ascii_case(t)) {
            continue;
        }
        if chars + t.chars().count() > MAX_TERMS_CHARS {
            break;
        }
        chars += t.chars().count() + 2;
        words.push(t);
    }
    let sep = if zh { "、" } else { ", " };
    let names = if zh { "相关名称：" } else { "Names: " };
    format!("{lead}{names}{}{}", words.join(sep), if zh { "。" } else { "." })
}

/// The names in a fleet worth teaching whisper: each worktree's folder and
/// the repository folder it sits beside, `first` (the pane's own worktree)
/// leading.
pub fn fleet_terms(worktree_paths: &[String], first: Option<&str>) -> Vec<String> {
    let mut ordered: Vec<&str> = Vec::new();
    if let Some(f) = first {
        ordered.push(f);
    }
    ordered.extend(worktree_paths.iter().map(String::as_str).filter(|p| Some(*p) != first));
    let mut out: Vec<String> = Vec::new();
    for path in ordered {
        let name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
        for word in [name.to_string(), name.replace(['-', '_'], " ")] {
            if !word.is_empty() && !out.contains(&word) {
                out.push(word);
            }
        }
    }
    out
}

/// What whisper wrote, tidied: segments joined, and nothing when all it
/// "heard" is a known filler for silence or the prompt read back.
pub fn clean(text: &str, prompt: &str) -> String {
    const FILLERS: &[&str] = &[
        "谢谢观看",
        "谢谢大家",
        "请不吝点赞 订阅 转发 打赏支持明镜与点点栏目",
        "字幕由Amara.org社区提供",
        "Thanks for watching!",
        "Thank you for watching.",
        "Thank you.",
        "you",
        "[BLANK_AUDIO]",
        "(silence)",
    ];
    let t = text.trim();
    let bare = t.trim_matches(|c: char| c.is_ascii_punctuation() || "。！，、".contains(c) || c.is_whitespace());
    if bare.is_empty() || FILLERS.iter().any(|f| f.trim_matches(|c: char| c.is_ascii_punctuation()).eq_ignore_ascii_case(bare)) {
        return String::new();
    }
    if prompt.contains(t) && t.chars().count() > 8 {
        return String::new();
    }
    full_width_in_chinese(t)
}

/// whisper writes Chinese with ASCII `,` `?` `!` `:` `;`; next to a Chinese
/// character (either side, skipping a space) they become the full-width
/// marks Chinese is typed with. A `.` only after one at the very end ("3.5"
/// and "README.md" keep theirs).
fn full_width_in_chinese(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let after_han = i > 0 && is_han(chars[i - 1]);
        let next = chars[i + 1..].iter().find(|c| **c != ' ');
        let near_han = after_han || next.is_some_and(|c| is_han(*c));
        let wide = match c {
            ',' if near_han => Some('，'),
            '?' if near_han => Some('？'),
            '!' if near_han => Some('！'),
            ':' if near_han => Some('：'),
            ';' if near_han => Some('；'),
            '.' if after_han && i + 1 == chars.len() => Some('。'),
            _ => None,
        };
        out.push(wide.unwrap_or(c));
    }
    // The space whisper leaves after a mark now written wide.
    out.replace("， ", "，").replace("？ ", "？").replace("！ ", "！").replace("： ", "：").replace("； ", "；")
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_follows_the_language() {
        let p = initial_prompt(Some("zh"), &["seahelm".into()]);
        assert!(p.starts_with("以下是"));
        assert!(p.contains("seahelm、Claude Code"));
        let p = initial_prompt(None, &["seahelm".into()]);
        assert!(p.starts_with("Spoken"));
        assert!(p.contains("seahelm, Claude Code"));
    }

    #[test]
    fn the_prompt_stays_short_and_unrepeated() {
        let many: Vec<String> = (0..200).map(|i| format!("worktree-name-{i}")).collect();
        let p = initial_prompt(Some("en"), &many);
        assert!(p.chars().count() < 300, "{p}");
        let p = initial_prompt(Some("en"), &["PR".into(), "pr".into()]);
        assert_eq!(p.matches("PR").count(), 1);
    }

    #[test]
    fn fleet_terms_lead_with_the_pane_and_split_names() {
        let paths = vec!["/w/seahelm".to_string(), "/w/seahelm-voice-input/".to_string()];
        let t = fleet_terms(&paths, Some("/w/seahelm-voice-input/"));
        assert_eq!(t, vec!["seahelm-voice-input", "seahelm voice input", "seahelm"]);
    }

    #[test]
    fn fillers_and_echoes_are_nothing() {
        assert_eq!(clean(" 谢谢观看。", ""), "");
        assert_eq!(clean("Thanks for watching!", ""), "");
        assert_eq!(clean("。", ""), "");
        let prompt = initial_prompt(Some("zh"), &[]);
        assert_eq!(clean("普通话夹杂英文术语，用简体中文书写。", &prompt), "");
        assert_eq!(clean(" 把 PR 合并了 ", &prompt), "把 PR 合并了");
        assert_eq!(clean("you know what, fix it", ""), "you know what, fix it");
    }

    #[test]
    fn chinese_gets_its_own_punctuation() {
        assert_eq!(clean("先把Seahelm的测试跑一遍,然后提交一个PR,合并到main分支,", ""), "先把Seahelm的测试跑一遍，然后提交一个PR，合并到main分支，");
        assert_eq!(clean("好的, 可以吗?", ""), "好的，可以吗？");
        assert_eq!(clean("版本3.5.", ""), "版本3.5.");
        assert_eq!(clean("改一下README.md里的说明.", ""), "改一下README.md里的说明。");
        assert_eq!(clean("Run the tests, then push.", ""), "Run the tests, then push.");
        assert_eq!(clean("用 Claude Code, 别用 Codex.", ""), "用 Claude Code，别用 Codex.");
    }

}
