import Foundation

/// The Schedules panel's words, in First Mate's language (the island's
/// `IslandLanguage`: the core's `autopilot.state` reading, else config.json).
struct ScheduleText {
    let language: IslandLanguage
    private var zh: Bool { language.isChinese }
    private func t(_ en: String, _ cn: String) -> String { zh ? cn : en }

    var title: String { t("Schedules", "定时任务") }
    var add: String { t("Add", "添加") }
    var refresh: String { t("Refresh", "刷新") }
    var close: String { t("Back to fleet", "返回列表") }
    var empty: String { t("No schedules yet. + adds one; agents can propose them too.", "还没有定时任务。点 + 添加，agent 也可以提议。") }
    var firstMateOff: String { t("First Mate is off — schedules won't run", "First Mate 已关闭，定时任务不会运行") }
    var firstMatePaused: String { t("First Mate is paused — schedules won't run", "First Mate 已暂停，定时任务不会运行") }
    var turnOn: String { t("Turn on", "开启") }
    var research: String { t("Research", "调研") }
    var projectTask: String { t("Project task", "项目任务") }
    var running: String { t("Running", "运行中") }
    var runNow: String { t("Run now", "立即运行") }
    var edit: String { t("Edit", "编辑") }
    var delete: String { t("Delete", "删除") }
    var cancel: String { t("Cancel", "取消") }
    var save: String { t("Save", "保存") }
    var open: String { t("Open", "打开") }
    var report: String { t("Report", "报告") }
    var last: String { t("Last", "上次") }
    var next: String { t("Next", "下次") }
    var ok: String { t("done", "完成") }
    var failed: String { t("failed", "失败") }
    var timedOut: String { t("timed out", "超时") }
    var inProgress: String { t("in progress", "进行中") }
    var invalidEntries: String { t("Unreadable entries in schedules.yml:", "schedules.yml 中无法读取的条目：") }

    func status(_ status: String) -> String {
        switch status {
        case "pending": return t("Waiting for you to enable", "等你启用")
        case "unconfirmed": return t("Changed outside seahelm — enable to confirm", "在 seahelm 之外被修改——启用以确认")
        case "disabled": return t("Disabled", "已停用")
        default: return t("Enabled", "已启用")
        }
    }

    func deleteConfirm(_ name: String) -> String { t("Delete schedule “\(name)”?", "删除定时任务“\(name)”？") }
    var deleteInfo: String { t("It stops running. Reports and worktrees it made stay.", "它将不再运行。已生成的报告和 worktree 会保留。") }

    // Editor
    var newTitle: String { t("New schedule", "新建定时任务") }
    var editTitle: String { t("Edit schedule", "编辑定时任务") }
    var name: String { t("Name", "名称") }
    var namePlaceholder: String { t("e.g. weekly-deps", "例如 weekly-deps") }
    var nameInvalid: String { t("Letters, digits, - and _ only", "只能用字母、数字、- 和 _") }
    var type: String { t("Type", "类型") }
    var project: String { t("Project", "项目") }
    var noProjects: String { t("No projects known", "没有已知项目") }
    var agent: String { t("Agent", "Agent") }
    var defaultAgent: String { t("Default", "默认") }
    var time: String { t("Time", "时间") }
    var everyDay: String { t("Every day", "每天") }
    var weekdays: String { t("Weekdays", "工作日") }
    var weekly: String { t("Weekly", "每周") }
    var monthly: String { t("Monthly", "每月") }
    var once: String { t("Once", "一次性") }
    var advanced: String { t("Advanced (cron)", "高级（cron）") }
    var on: String { t("on", "于") }
    func dayOfMonth(_ d: Int) -> String { t("day \(d)", "\(d) 日") }
    var cronPlaceholder: String { t("minute hour day month weekday, e.g. 0 9 * * 1", "分 时 日 月 周，例如 0 9 * * 1") }
    var brief: String { t("Task", "内容") }
    var maxMinutes: String { t("Time limit", "时长上限") }
    var minutesUnit: String { t("minutes", "分钟") }
    var briefRequired: String { t("Say what it should do", "请写下要做什么") }
    var projectRequired: String { t("Pick a project", "请选择项目") }
    var cronRequired: String { t("Enter a cron expression", "请填写 cron 表达式") }

    func weekdayNames() -> [String] {
        zh ? ["周日", "周一", "周二", "周三", "周四", "周五", "周六"]
           : ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]
    }

    /// "in 3 h · Tue 09:00" style: relative, then the local time.
    func when(_ date: Date, now: Date = Date()) -> String {
        let relative = RelativeDateTimeFormatter()
        relative.locale = Locale(identifier: zh ? "zh_CN" : "en_US")
        relative.unitsStyle = .short
        let absolute = DateFormatter()
        absolute.locale = relative.locale
        absolute.setLocalizedDateFormatFromTemplate("EEE MMMd HH:mm")
        return "\(relative.localizedString(for: date, relativeTo: now)) · \(absolute.string(from: date))"
    }
}
