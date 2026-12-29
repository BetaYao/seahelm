//! Port of Tests/ChoiceOptionParserTests.swift.

use seahelm_core_scan::choices::{self, ChoiceOption, DEFAULT_BOTTOM_LINES};

fn parse(screen: &str) -> Vec<ChoiceOption> {
    choices::parse(screen, DEFAULT_BOTTOM_LINES)
}

fn indices(opts: &[ChoiceOption]) -> Vec<usize> {
    opts.iter().map(|o| o.index).collect()
}

fn lines(l: &[&str]) -> String {
    l.join("\n")
}

#[test]
fn parses_permission_prompt() {
    let screen = lines(&[
        "Bash command",
        "gh pr checks 4552 --watch",
        "",
        "Do you want to proceed?",
        "❯ 1. Yes",
        "  2. Yes, and don't ask again for bash commands",
        "  3. No, and tell Claude what to do differently",
    ]);
    let opts = parse(&screen);
    assert_eq!(opts.len(), 3);
    assert_eq!(opts[0].index, 1);
    assert_eq!(opts[0].label, "Yes");
    assert!(opts[0].selected);
    assert!(!opts[1].selected);
    assert_eq!(opts[2].label, "No, and tell Claude what to do differently");
}

#[test]
fn parses_ask_user_question() {
    let opts = parse(&lines(&["Which auth method?", "  1. OAuth", "❯ 2. JWT"]));
    assert_eq!(indices(&opts), [1, 2]);
    assert_eq!(opts[1].label, "JWT");
    assert!(opts[1].selected);
}

#[test]
fn parses_codex_approval_with_wrapped_option_and_footer() {
    let screen = lines(&[
        "Would you like to run the following command?",
        "",
        "Environment: local",
        "",
        "Reason: Allow me to rebase the PR branch onto the latest main and",
        "resolve its conflicts?",
        "",
        "$ git rebase origin/main",
        "",
        "❯ 1. Yes, proceed (y)",
        "  2. Yes, and don't ask again for commands that start with `git rebase",
        "     origin/main` (p)",
        "  3. No, and tell Codex what to do differently (esc)",
        "",
        "Press enter to confirm or esc to cancel",
    ]);
    let opts = parse(&screen);
    assert_eq!(indices(&opts), [1, 2, 3]);
    assert_eq!(opts[1].label, "Yes, and don't ask again for commands that start with `git rebase origin/main` (p)");
    assert!(opts[0].selected);
}

/// Codex pins a composer and a `model · cwd` line under its dialog.
#[test]
fn keeps_codex_options_above_composer_and_status_footer() {
    let screen = lines(&[
        "Would you like to make the following edits?",
        "",
        "› 1. Yes, proceed (y)",
        "  2. Yes, and don't ask again for these files (a)",
        "  3. No, and tell Codex what to do differently (esc)",
        "",
        "  Press enter to confirm or esc to cancel",
        "",
        "",
        "› Write tests for @filename",
        "",
        "  gpt-5.6-terra medium · /Volumes/openbeta/workspace/seahelm",
    ]);
    let opts = parse(&screen);
    assert_eq!(indices(&opts), [1, 2, 3]);
    assert_eq!(opts[0].label, "Yes, proceed (y)");
    assert!(opts[0].selected);
}

#[test]
fn keeps_codex_options_above_status_footer_only() {
    let screen = lines(&[
        "Would you like to make the following edits?",
        "",
        "› 1. Yes, proceed (y)",
        "  2. Yes, and don't ask again for these files (a)",
        "  3. No, and tell Codex what to do differently (esc)",
        "",
        "  Press enter to confirm or esc to cancel",
        "",
        "  gpt-5.6-terra medium · /Volumes/openbeta/workspace/seahelm",
    ]);
    assert_eq!(indices(&parse(&screen)), [1, 2, 3]);
}

#[test]
fn ignores_non_consecutive_prose() {
    let screen = lines(&["Here's the plan:", "1. First do this", "Then some explanation text.", "2. Then do that"]);
    assert!(parse(&screen).is_empty());
}

#[test]
fn ignores_single_option() {
    assert!(parse("1. Only one").is_empty());
}

#[test]
fn does_not_return_stale_choice_above_new_output() {
    let screen = lines(&["❯ 1. Approve", "  2. Reject", "", "The command completed successfully."]);
    assert!(parse(&screen).is_empty());
}

#[test]
fn empty_screen() {
    assert!(parse("").is_empty());
}

#[test]
fn recognises_the_ask_user_question_dialog() {
    let question = lines(&[
        "←  ☐ Fruits  ✔ Submit  →",
        "Pick fruits",
        "❯ 1. [ ] Apple",
        "         Apple",
        "  2. [ ] Banana",
        "  3. [ ] Type something",
        "     Submit",
        "────────────────────────────",
        "  4. Chat about this",
        "Enter to select · ↑/↓ to navigate · Esc to cancel",
    ]);
    assert!(choices::is_agent_question_dialog(&question, DEFAULT_BOTTOM_LINES));
    let review = lines(&[
        "Review your answers",
        " ● Pick fruits",
        "   → Apple",
        "Ready to submit your answers?",
        "❯ 1. Submit answers",
        "  2. Cancel",
    ]);
    assert!(choices::is_agent_question_dialog(&review, DEFAULT_BOTTOM_LINES));
    assert!(choices::is_question_review(&review));
    // Claude Code 2.1.3xx: no "Ready to submit" line over the list.
    let review = lines(&[
        "←  ☒ 旧页面  ☒ PR 范围  ✔ Submit  →",
        "Review your answers",
        "  ● 线路列表的 AI识别、批量上传两个页面怎么处理？",
        "    → 列表去掉入口，详情页保留改岩点 (Recommended)",
        " ● 新的「新增线路」页放在哪个 PR?",
        "   → 继续放在 #12580",
        "",
        "❯ 1. Submit answers",
        "  2. Cancel",
    ]);
    assert!(choices::is_agent_question_dialog(&review, DEFAULT_BOTTOM_LINES));
    assert!(choices::is_question_review(&review));
    assert!(!choices::is_question_review(&question));
}

#[test]
fn permission_prompt_is_not_the_question_dialog() {
    let prompt = lines(&[
        "Do you want to proceed?",
        "❯ 1. Yes",
        "  2. Yes, and don't ask again for bash commands",
        "  3. No, and tell Claude what to do differently",
        "Esc to cancel",
    ]);
    assert!(!choices::is_agent_question_dialog(&prompt, DEFAULT_BOTTOM_LINES));
}

#[test]
fn parses_claudes_unnumbered_folder_trust_menu() {
    let screen = [
        " Quick safety check: Is this a project you created or one you trust? (Like your",
        " own code, a well-known open source project, or work from your team).",
        " Claude Code'll be able to read, edit, and execute files here.",
        " Security guide",
        " ❯ No, exit",
        "   Yes, I trust this folder",
        " Enter to confirm · Esc to cancel",
    ]
    .join("\n");
    let o = parse(&screen);
    assert_eq!(o.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), vec!["No, exit", "Yes, I trust this folder"]);
    assert_eq!(o.iter().map(|o| o.selected).collect::<Vec<_>>(), vec![true, false]);
    assert_eq!(o[1].index, 2);
}

#[test]
fn unnumbered_menus_need_the_footer_and_one_cursor() {
    // No "Enter to confirm": ordinary output, not a menu.
    assert!(parse(" ❯ No, exit\n   Yes, I trust this folder\n").is_empty());
    // Two cursors.
    assert!(parse(" ❯ a\n ❯ b\n Enter to confirm\n").is_empty());
    // One row.
    assert!(parse(" ❯ only\n Enter to confirm\n").is_empty());
    // A row at another indent ends the menu above it.
    let o = parse("some text\n ❯ a\n   b\n Enter to confirm · Esc to cancel");
    assert_eq!(o.len(), 2);
}

/// Claude Code 2.1's `/model`: its effort row and a tip sit between the list
/// and the footer, and must not make the list stale.
const MODEL_PICKER: &[&str] = &[
    " ▐▛███▛█   Claude Code v2.1.326",
    "",
    "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔",
    "   Select model",
    "   Switch between Claude models. Your pick becomes the default for new sessions. For other or older models, use ",
    "   --model.",
    "",
    "     1.  Default (recommended)  Opus 5.5 · Best for everyday, complex tasks",
    "   ❯ 2.  Opus 5.5 ✔             For complex work and everyday tasks",
    "     3.  Fable 5.2              For your toughest challenges",
    "     ▸   More models             ",
    "",
    "   ◐ Medium effort (default) ←/→ to adjust",
    "",
    "   Use /fast to turn on fast mode (Opus 5.5).",
    "",
    "   Enter to set as default · s to use this session only · Esc to cancel",
];

#[test]
fn parses_a_slash_command_picker_with_text_under_its_list() {
    let screen = lines(MODEL_PICKER);
    let opts = parse(&screen);
    assert_eq!(indices(&opts), [1, 2, 3]);
    assert!(opts[1].selected);
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES).as_deref(), Some("Select model"));
    assert_eq!(choices::tidy_menu_label(&opts[1].label), "Opus 5.5 ✔ · For complex work and everyday tasks");
    assert_eq!(choices::tidy_menu_label(&opts[0].label), "Default (recommended) · Opus 5.5 · Best for everyday, complex tasks");
    assert_eq!(choices::session_only_key(&screen, DEFAULT_BOTTOM_LINES).as_deref(), Some("s"));
}

#[test]
fn a_picker_list_is_stale_once_its_footer_is_gone() {
    // Closed: the list is in the scrollback, the agent's reply under it.
    let mut l: Vec<&str> = MODEL_PICKER[..MODEL_PICKER.len() - 2].to_vec();
    l.extend(["", "⎿  Set model to Fable 5.2", "", "> ", "  ? for shortcuts"]);
    let screen = lines(&l);
    assert!(parse(&screen).is_empty());
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES), None);
}

#[test]
fn a_footer_far_below_an_old_list_does_not_revive_it() {
    let mut l = vec!["❯ 1. Yes", "  2. No"];
    let filler = ["output a", "output b", "output c", "output d", "output e", "output f", "output g", "output h"];
    l.extend(filler);
    l.push("Esc to cancel");
    assert!(parse(&lines(&l)).is_empty());
}

#[test]
fn a_permission_prompt_has_no_menu_title() {
    let screen = lines(&[
        "────────────────────────────────",
        " Bash command",
        "   ls",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel · Tab to amend",
    ]);
    assert_eq!(parse(&screen).len(), 2);
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES), None);
    assert_eq!(choices::session_only_key(&screen, DEFAULT_BOTTOM_LINES), None);
}

#[test]
fn reads_a_permission_dialog_taller_than_the_choice_window() {
    let mut l = vec![
        "earlier output",
        "────────────────────────────────────────",
        " Bash command",
        "   Live test the start panel",
        " ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄",
    ];
    let cmd: Vec<String> = (0..30).map(|i| format!("   │ line {i}")).collect();
    l.extend(cmd.iter().map(String::as_str));
    l.extend([
        " ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄",
        " This shell -c script runs rm and could not be checked",
        " ⚠ Claude Code will automatically block this request in 1:10, to avoid holding up an unattended session",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel · Tab to amend",
    ]);
    let d = choices::dialog(&lines(&l)).expect("dialog");
    assert_eq!(d.title, "Bash command");
    assert_eq!(d.question, "Do you want to proceed?");
    assert!(d.body.starts_with("Live test the start panel\nline 0\n"));
    assert!(d.body.ends_with('…'));
    assert!(!d.body.contains("automatically block"));
    // A short one keeps its warning lines, uncut.
    let short = lines(&[
        "────────────────────────────────────────",
        " Bash command",
        " Tip: auto mode handles these prompts for you",
        "   rm -rf build",
        " This command deletes files",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
    ]);
    let d = choices::dialog(&short).expect("dialog");
    assert_eq!(d.body, "rm -rf build\nThis command deletes files");
    assert!(choices::dialog("❯ 1. Yes\n  2. No").is_none());
}

#[test]
fn a_dialog_above_blank_rows_is_found() {
    let mut l = vec!["Do you want to proceed?", "❯ 1. Yes", "  2. No", "", "Esc to cancel · Tab to amend"];
    l.extend(std::iter::repeat("").take(30));
    assert_eq!(parse(&lines(&l)).len(), 2);
}

/// Codex 0.167's `/model`: no rule over it, the title a few blank rows above.
#[test]
fn reads_codex_model_picker() {
    let screen = lines(&[
        "  >_ OpenAI Codex (v0.167.0)",
        "",
        "  Select Model and Effort",
        "",
        "",
        "  1. GPT-6.1-Sol           Latest workhorse model for coding and everyday work.",
        "  2. GPT-6-Astra           Frontier intelligence for the most demanding work.",
        "› 3. GPT-6-Luna (current)  Fast and affordable model for easier tasks.",
        "",
        "  enter select · esc back",
    ]);
    let opts = parse(&screen);
    assert_eq!(indices(&opts), [1, 2, 3]);
    assert!(opts[2].selected);
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES).as_deref(), Some("Select Model and Effort"));
    assert_eq!(choices::tidy_menu_label(&opts[2].label), "GPT-6-Luna (current) · Fast and affordable model for easier tasks.");
    assert_eq!(choices::session_only_key(&screen, DEFAULT_BOTTOM_LINES), None);
}

#[test]
fn a_rule_far_above_a_picker_is_not_its_title_rule() {
    let mut l = vec!["────────────────────────────────", "  old prompt"];
    l.extend(std::iter::repeat("  output").take(10));
    l.extend(["", "  Pick one", "", "› 1. A", "  2. B", "", "  enter select · esc back"]);
    assert_eq!(choices::menu_title(&lines(&l), DEFAULT_BOTTOM_LINES).as_deref(), Some("Pick one"));
}

#[test]
fn reads_codex_update_prompt_title() {
    let screen = lines(&[
        "  Update available · 0.167.0 → 0.169.0",
        "  Release notes: https://github.com/openai/codex/releases/latest",
        "› 1. Update now (runs `brew upgrade --cask codex`)",
        "  2. Skip",
        "  3. Skip until next version",
        "  enter continue · esc skip",
    ]);
    assert_eq!(parse(&screen).len(), 3);
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES).as_deref(), Some("Update available · 0.167.0 → 0.169.0"));
}

#[test]
fn reads_codex_session_key() {
    let screen = lines(&[
        "  Select Reasoning Level for GPT-6-Sol",
        "  1. Low               Fast responses with lighter reasoning",
        "› 2. Medium (default)  Balances speed and reasoning depth for everyday tasks",
        "  enter default · s session · esc back",
    ]);
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES).as_deref(), Some("Select Reasoning Level for GPT-6-Sol"));
    assert_eq!(choices::session_only_key(&screen, DEFAULT_BOTTOM_LINES).as_deref(), Some("s"));
}

/// Codex 0.167's command approval: no rule, the question first.
#[test]
fn reads_codex_command_approval() {
    let screen = lines(&[
        "• Earlier reply from Codex.",
        "",
        "",
        "",
        "",
        "  Would you like to run the following command?",
        "",
        "  Environment: local",
        "",
        "  Reason: Do you want to allow creating /tmp/x?",
        "",
        "  $ touch /tmp/x",
        "",
        "",
        "› 1. Yes, proceed (y)",
        "  2. Yes, and don't ask again for commands that start with `touch /tmp/x` (p)",
        "  3. No, and tell Codex what to do differently (esc)",
        "",
        "  Press enter to confirm or esc to cancel",
    ]);
    assert_eq!(parse(&screen).len(), 3);
    assert_eq!(choices::menu_title(&screen, DEFAULT_BOTTOM_LINES), None);
    let d = choices::dialog(&screen).expect("dialog");
    assert_eq!(d.title, "");
    assert_eq!(d.question, "Would you like to run the following command?");
    assert_eq!(d.body, "Environment: local\nReason: Do you want to allow creating /tmp/x?\n$ touch /tmp/x");
}

#[test]
fn an_unruled_dialog_stops_at_the_conversation() {
    let screen = lines(&["› my prompt", "  Allow this?", "  $ ls", "› 1. Yes", "  2. No"]);
    let d = choices::dialog(&screen).expect("dialog");
    assert_eq!((d.title.as_str(), d.question.as_str(), d.body.as_str()), ("", "Allow this?", "$ ls"));
}

/// Cursor Agent's AskQuestion, as it draws it: a box, every row a checkbox,
/// labels wrapped under themselves, the free-text row last.
fn cursor_question(prompt: &str, rows: &[&str]) -> String {
    let mut l = vec![
        "    apps/daemon/src/http/ui/chat.html".to_string(),
        " ┌──────────────────────────────────────────────────────┐".to_string(),
        " │ 要先补哪几个 CLI？                                   │".to_string(),
        " │                                                      │".to_string(),
        " │ Question 1 of 2                                      │".to_string(),
        " │                                                      │".to_string(),
    ];
    for p in prompt.split('\n') {
        l.push(format!(" │ {p:<52} │"));
    }
    l.push(" │                                                      │".to_string());
    for r in rows {
        l.push(format!(" │ {r:<52} │"));
    }
    l.push(" │                                                      │".to_string());
    l.push(" │ ↑/↓ option · ←/→ question · Space select · Enter     │".to_string());
    l.push(" │ next/submit · Esc to skip                            │".to_string());
    l.push(" └──────────────────────────────────────────────────────┘".to_string());
    l.join("\n")
}

#[test]
fn reads_a_cursor_multi_select_question() {
    let screen = cursor_question(
        "1. 我盘点出的缺口见上面。你想先做哪几组？（可多选，我按\n你的选择开分支实现） (multi-select)",
        &[
            "  › [ ] session：列出/查看会话、读消息、发消息、归档、",
            "        加减参与者（agent 现在只能用 MCP 做这些）",
            "    [x] knowledge: search and read the knowledge",
            "        base, publish the inbox",
            "    [ ] channel send",
            "    [ ] Other: (type to answer)",
        ],
    );
    let c = choices::checklist(&screen).expect("checklist");
    assert_eq!(c.title, "要先补哪几个 CLI？");
    assert_eq!(c.prompt, "我盘点出的缺口见上面。你想先做哪几组？（可多选，我按你的选择开分支实现）");
    assert!(c.multi);
    let labels: Vec<&str> = c.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "session：列出/查看会话、读消息、发消息、归档、加减参与者（agent 现在只能用 MCP 做这些）",
            "knowledge: search and read the knowledge base, publish the inbox",
            "channel send",
        ]
    );
    assert_eq!((c.checked.clone(), c.cursor), (vec![1], 0));
    assert!(c.options[0].selected);
    // The choice scan offers the same rows, so the pane waits on the user.
    assert_eq!(parse(&screen).len(), 3);
}

#[test]
fn reads_a_cursor_single_choice_question() {
    let screen = cursor_question("1. Which database?", &["    [ ] Postgres", "  › [ ] SQLite", "    [ ] Other: (type to answer)"]);
    let c = choices::checklist(&screen).expect("checklist");
    assert!(!c.multi);
    assert_eq!(c.prompt, "Which database?");
    assert_eq!(c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Postgres", "SQLite"]);
    assert_eq!((c.checked.len(), c.cursor), (0, 1));
}

#[test]
fn a_cursor_question_answered_is_no_longer_read() {
    let mut screen = cursor_question("1. Which database?", &["  › [x] Postgres", "    [ ] SQLite"]);
    screen.push_str("\n• Using Postgres.\n  Writing the schema now, then the migrations.\n  ⬢ Running");
    assert_eq!(choices::checklist(&screen), None);
    assert!(parse(&screen).is_empty());
}

#[test]
fn a_box_frame_comes_off() {
    assert_eq!(choices::unbox_line(" │   › [ ] a  │"), "   › [ ] a  ");
    assert_eq!(choices::unbox_line(" └────┘"), "");
    assert_eq!(choices::unbox_line("plain │ text"), "plain │ text");
}

#[test]
fn a_rule_under_the_permission_footer_keeps_the_list() {
    // Claude Code 2.1 closes the dialog with a rule below "Esc to cancel".
    let screen = lines(&[
        "⏺ Removing the temporary clone",
        "────────────────────────────────────────",
        " Bash command",
        " Remove the temporary clone",
        " ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        " rm -rf /tmp/k8s-scan",
        " ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        " │ Dangerous rm operation on working directory or its ancestor: /tmp/k8s-scan",
        " ⚠ Claude Code will automatically block this request in 1:32, to avoid holding up an unattended session",
        "",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel · Tab to amend",
        "────────────────────────────────────────",
        "",
    ]);
    let opts = parse(&screen);
    assert_eq!(indices(&opts), [1, 2]);
    assert!(opts[0].selected);
    assert_eq!(choices::dialog(&screen).expect("dialog").title, "Bash command");
}

#[test]
fn reads_antigravity_ask_question_with_column_zero_wrapped_options() {
    let screen = lines(&[
        "? 当前工作区有 4 个未跟踪文件（PDF / 2 份 HTML / 4K PNG）。仓库规则中 docs/** 仅 .md 与",
        ".png 豁免 Issue/clarified 门禁，希望按哪种范围提 PR?",
        "",
        "Question",
        "─────────────────────────────────────────────────────────────────────────────",
        "",
        "Question 1/1: 当前工作区有 4 个未跟踪文件（PDF / 2 份 HTML / 4K PNG）。仓库规则中 docs/**",
        "仅 .md 与 .png 豁免 Issue/clarified 门禁，希望按哪种范围提 PR?",
        "",
        "> 1. (Recommended) 只提交 Markdown 终稿 + 4K 产品结构图 PNG（命中 docs 白名单，免 clarified",
        "门禁、不塞 4.4MB PDF，直接绿灯建 PR）",
        "  2. 把 4 个文件（PDF + 两份 HTML + 4K PNG）全部提交入库（按规则走事后补单，先展示补单",
        "Issue 草案供确认并打 clarified 后再建 PR）",
        "  3. 把 Markdown + 4K PNG + 两份 HTML 一起提交，不提交 PDF（同样走事后补单确认后建 PR）",
        "  4. Write-in...",
        "",
        "● ↑/↓ Navigate · enter Select · esc Skip",
        "esc to cancel                 auto · Gemini Neon · high · ⚑ 1 needs you · alt+[ agents",
    ]);
    let opts = parse(&screen);
    assert_eq!(indices(&opts), [1, 2, 3, 4]);
    assert!(opts[0].selected);
    assert_eq!(
        opts[0].label,
        "(Recommended) 只提交 Markdown 终稿 + 4K 产品结构图 PNG（命中 docs 白名单，免 clarified 门禁、不塞 4.4MB PDF，直接绿灯建 PR）"
    );
    assert_eq!(
        opts[1].label,
        "把 4 个文件（PDF + 两份 HTML + 4K PNG）全部提交入库（按规则走事后补单，先展示补单 Issue 草案供确认并打 clarified 后再建 PR）"
    );
    assert!(choices::is_free_text_option(&opts[3].label));
    let d = choices::dialog(&screen).expect("dialog");
    assert_eq!(d.title, "Question 1/1");
    assert_eq!(
        d.question,
        "当前工作区有 4 个未跟踪文件（PDF / 2 份 HTML / 4K PNG）。仓库规则中 docs/** 仅 .md 与 .png 豁免 Issue/clarified 门禁，希望按哪种范围提 PR?"
    );
    assert_eq!(d.body, "");
}

#[test]
fn reads_antigravity_multi_select_question() {
    let screen = lines(&[
        "Question",
        "──────────────────────────────────────────────────────────",
        "",
        "Question 1/2: Which files should be included in the PR?",
        "",
        "> 1. [ ] docs/plan.md",
        "  2. [✓] docs/diagram.png",
        "  3. [ ] docs/report.pdf",
        "  4. Write-in...",
        "",
        "● ↑/↓ Navigate · space Toggle · enter Submit · esc Skip",
        "esc to cancel                 auto · Gemini Neon · high",
    ]);
    let c = choices::checklist(&screen).expect("checklist");
    assert!(c.multi);
    assert_eq!(c.title, "Question 1/2");
    assert_eq!(c.prompt, "Which files should be included in the PR?");
    assert_eq!(
        c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
        ["docs/plan.md", "docs/diagram.png", "docs/report.pdf"]
    );
    assert_eq!((c.checked, c.cursor), (vec![1], 0));
    assert_eq!(parse(&screen).len(), 3);
}

#[test]
fn reads_grok_dotless_question_card_single_and_multi_select() {
    let single = lines(&[
        "╭────────────────────────────────────────────────────────╮",
        "│ 按上面的草案创建这个 Bug Issue 吗？                     │",
        "│                                                        │",
        "│ ❯ 1 创建 Issue                                         │",
        "│   2 先修改草案                                         │",
        "│   3 取消                                               │",
        "│   z Type your answer here                              │",
        "│                                                        │",
        "│ ↑/↓ navigate · Enter select · Shift+X dismiss          │",
        "╰────────────────────────────────────────────────────────╯",
    ]);
    let opts = parse(&single);
    assert_eq!(indices(&opts), [1, 2, 3]);
    assert!(opts[0].selected);
    assert_eq!(opts.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["创建 Issue", "先修改草案", "取消"]);
    let d = choices::dialog(&single).expect("dialog");
    assert_eq!(d.question, "按上面的草案创建这个 Bug Issue 吗？");

    let multi = lines(&[
        "╭────────────────────────────────────────────────────────╮",
        "│ 新菜单「线路标定」先开给哪些租户？                      │",
        "│                                                        │",
        "│ ❯ 1 [ ] 香蕉攀岩                                       │",
        "│   2 [x] 嘉乐道                                         │",
        "│   3 [ ] 全部灰度租户                                   │",
        "│   z Type your answer here                              │",
        "│                                                        │",
        "│ ↑/↓ navigate · Space toggle · Enter submit · Shift+X   │",
        "╰────────────────────────────────────────────────────────╯",
    ]);
    let c = choices::checklist(&multi).expect("checklist");
    assert!(c.multi);
    assert_eq!(c.prompt, "新菜单「线路标定」先开给哪些租户？");
    assert_eq!(c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["香蕉攀岩", "嘉乐道", "全部灰度租户"]);
    assert_eq!((c.checked, c.cursor), (vec![1], 0));
}

#[test]
fn dotless_prose_is_not_mistaken_for_a_grok_question() {
    let git_stat = lines(&["> 1 file changed", "  2 insertions(+)"]);
    assert!(parse(&git_stat).is_empty());
    let grok_no_glyph = lines(&["按上面的草案创建这个 Bug Issue 吗？", "  1 创建 Issue", "  2 先修改草案"]);
    let opts = choices::parse_with_hint(&grok_no_glyph, DEFAULT_BOTTOM_LINES, true);
    assert_eq!(indices(&opts), [1, 2]);
    assert!(opts[0].selected);
}
