import Foundation

/// One entry of seahelm-core's `schedule.list` (`first_mate/research.rs`):
/// the job as written in `schedules.yml`, plus what the core says about it.
struct ScheduleJob: Equatable {
    enum Kind: String { case research, project }

    var name: String
    var cron: String?
    var at: String?
    var brief: String
    var enabled: Bool
    var maxMinutes: Int
    var pauseAboveUsage: Double
    var kind: Kind
    var repo: String?
    var agent: String?

    // Read-only, from the core.
    var status = "enabled"
    var whenText = ""
    var nextRun: Date?
    var running = false
    var lastRun: ScheduleRun?

    init(name: String, cron: String?, at: String?, brief: String, enabled: Bool,
         maxMinutes: Int = 30, pauseAboveUsage: Double = 80, kind: Kind = .research,
         repo: String? = nil, agent: String? = nil) {
        self.name = name
        self.cron = cron
        self.at = at
        self.brief = brief
        self.enabled = enabled
        self.maxMinutes = maxMinutes
        self.pauseAboveUsage = pauseAboveUsage
        self.kind = kind
        self.repo = repo
        self.agent = agent
    }

    init?(json d: [String: Any]) {
        guard let name = d["name"] as? String else { return nil }
        let budget = d["budget"] as? [String: Any] ?? [:]
        self.init(
            name: name,
            cron: (d["cron"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            at: d["at"] as? String,
            brief: d["brief"] as? String ?? "",
            enabled: d["enabled"] as? Bool ?? false,
            maxMinutes: (budget["max_minutes"] as? NSNumber)?.intValue ?? 30,
            pauseAboveUsage: (budget["pause_above_usage"] as? NSNumber)?.doubleValue ?? 80,
            kind: Kind(rawValue: d["kind"] as? String ?? "") ?? .research,
            repo: d["repo"] as? String,
            agent: d["agent"] as? String)
        status = d["status"] as? String ?? (enabled ? "enabled" : "disabled")
        whenText = d["when_text"] as? String ?? ""
        nextRun = (d["next_run"] as? NSNumber).map { Date(timeIntervalSince1970: $0.doubleValue) }
        running = d["running"] as? Bool ?? false
        lastRun = (d["last_run"] as? [String: Any]).map(ScheduleRun.init(json:))
    }

    /// The job as `schedule.add` / `schedule.update` take it. The core
    /// rejects null, so absent keys are left out rather than sent empty.
    var params: [String: Any] {
        var p: [String: Any] = [
            "name": name, "brief": brief, "enabled": enabled,
            "budget": ["max_minutes": maxMinutes, "pause_above_usage": pauseAboveUsage],
            "kind": kind.rawValue,
        ]
        if let cron, !cron.isEmpty { p["cron"] = cron } else if let at { p["at"] = at }
        if kind == .project {
            if let repo { p["repo"] = repo }
            if let agent, !agent.isEmpty { p["agent"] = agent }
        }
        return p
    }

    /// Letters, digits, - and _ — what the core's `Job::validate` accepts.
    static func isValidName(_ name: String) -> Bool {
        !name.isEmpty && name.utf8.count <= 80
            && name.unicodeScalars.allSatisfy { $0.isASCII && (CharacterSet.alphanumerics.contains($0) || $0 == "-" || $0 == "_") }
    }
}

/// A job's last run, research or project.
struct ScheduleRun: Equatable {
    var started: Date?
    var finished: Bool
    var finishedAt: Date?
    var ok: Bool
    var timedOut: Bool
    var worktreePath: String?
    var paneSessionKey: String?
    var branch: String?
    var summary: String?
    var report: String?

    init(json d: [String: Any]) {
        started = (d["started"] as? NSNumber).map { Date(timeIntervalSince1970: $0.doubleValue) }
        finished = d["finished"] as? Bool ?? false
        finishedAt = (d["finished_at"] as? NSNumber).map { Date(timeIntervalSince1970: $0.doubleValue) }
        ok = d["ok"] as? Bool ?? false
        timedOut = d["timed_out"] as? Bool ?? false
        worktreePath = (d["worktree_path"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        paneSessionKey = (d["pane_session_key"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        branch = d["branch"] as? String
        summary = d["summary"] as? String
        report = d["report"] as? String
    }
}

/// When a job fires, as the editor's presets put it. Round-trips a cron the
/// presets can express; anything else stays `.cron` (Advanced) verbatim.
enum ScheduleTiming: Equatable {
    case daily(hour: Int, minute: Int)
    case weekdays(hour: Int, minute: Int)
    /// `weekday`: 0 = Sunday, as cron counts.
    case weekly(weekday: Int, hour: Int, minute: Int)
    case monthly(day: Int, hour: Int, minute: Int)
    /// Local "YYYY-MM-DD HH:MM".
    case once(at: String)
    case cron(String)

    init(cron: String?, at: String?) {
        if let at, cron?.isEmpty ?? true {
            self = .once(at: at)
            return
        }
        let text = cron ?? ""
        let f = text.split(whereSeparator: \.isWhitespace).map(String.init)
        guard f.count == 5,
              let minute = Self.plainInt(f[0], 0...59),
              let hour = Self.plainInt(f[1], 0...23),
              f[3] == "*" else {
            self = .cron(text)
            return
        }
        switch (f[2], f[4]) {
        case ("*", "*"):
            self = .daily(hour: hour, minute: minute)
        case ("*", "1-5"):
            self = .weekdays(hour: hour, minute: minute)
        case ("*", let dow):
            if let d = Self.plainInt(dow, 0...6) {
                self = .weekly(weekday: d, hour: hour, minute: minute)
            } else {
                self = .cron(text)
            }
        case (let dom, "*"):
            if let d = Self.plainInt(dom, 1...31) {
                self = .monthly(day: d, hour: hour, minute: minute)
            } else {
                self = .cron(text)
            }
        default:
            self = .cron(text)
        }
    }

    var cron: String? {
        switch self {
        case .daily(let h, let m): return "\(m) \(h) * * *"
        case .weekdays(let h, let m): return "\(m) \(h) * * 1-5"
        case .weekly(let d, let h, let m): return "\(m) \(h) * * \(d)"
        case .monthly(let d, let h, let m): return "\(m) \(h) \(d) * *"
        case .once: return nil
        case .cron(let text): return text.trimmingCharacters(in: .whitespaces)
        }
    }

    var at: String? {
        if case .once(let at) = self { return at }
        return nil
    }

    /// "YYYY-MM-DD HH:MM" in `calendar`'s time zone, as the core reads `at`.
    static func atString(from date: Date, calendar: Calendar = .current) -> String {
        let c = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: date)
        return String(format: "%04d-%02d-%02d %02d:%02d",
                      c.year ?? 0, c.month ?? 0, c.day ?? 0, c.hour ?? 0, c.minute ?? 0)
    }

    static func date(fromAt at: String, calendar: Calendar = .current) -> Date? {
        let parts = at.split(whereSeparator: { $0 == "-" || $0 == " " || $0 == ":" }).compactMap { Int($0) }
        guard parts.count == 5 else { return nil }
        return calendar.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2],
                                                  hour: parts[3], minute: parts[4]))
    }

    /// A bare number in range: "*/5", "1,3" or "MON" are not presets.
    private static func plainInt(_ s: String, _ range: ClosedRange<Int>) -> Int? {
        guard !s.isEmpty, s.allSatisfy(\.isASCII), s.allSatisfy(\.isNumber), let n = Int(s), range.contains(n) else { return nil }
        return n
    }
}

/// `schedule.list` as a whole.
struct ScheduleListing: Equatable {
    var jobs: [ScheduleJob] = []
    /// Entries `schedules.yml` holds that do not parse, by name when they have one.
    var invalid: [String] = []
    var firstMateRunning = false
    var firstMatePaused = false

    init() {}

    init(json r: [String: Any]) {
        jobs = (r["schedules"] as? [[String: Any]] ?? []).compactMap(ScheduleJob.init(json:))
        invalid = (r["invalid"] as? [[String: Any]] ?? []).map {
            ($0["name"] as? String) ?? "#\(($0["index"] as? NSNumber)?.intValue ?? 0)"
        }
        let fm = r["first_mate"] as? [String: Any] ?? [:]
        firstMateRunning = fm["running"] as? Bool ?? false
        firstMatePaused = fm["paused"] as? Bool ?? false
    }
}

/// seahelm-core's `schedule.*` and `worktree.options`. Blocking; never on main.
/// Failures come back as the message to show.
enum CoreSchedules {
    struct Options {
        var repos: [(name: String, path: String)] = []
        var agents: [(id: String, label: String)] = []
    }

    static func list() -> Result<ScheduleListing, ScheduleError> {
        call("schedule.list", [:]).map(ScheduleListing.init(json:))
    }

    static func add(_ job: ScheduleJob) -> Result<Void, ScheduleError> {
        call("schedule.add", job.params).map { _ in () }
    }

    static func update(_ job: ScheduleJob) -> Result<Void, ScheduleError> {
        call("schedule.update", job.params).map { _ in () }
    }

    static func setEnabled(_ name: String, _ enabled: Bool) -> Result<Void, ScheduleError> {
        call("schedule.set_enabled", ["name": name, "enabled": enabled]).map { _ in () }
    }

    static func remove(_ name: String) -> Result<Void, ScheduleError> {
        call("schedule.remove", ["name": name]).map { _ in () }
    }

    static func runNow(_ name: String) -> Result<Void, ScheduleError> {
        call("schedule.run_now", ["name": name], timeout: 30).map { _ in () }
    }

    static func options() -> Options {
        guard case .success(let r) = CoreSocketClient.call("worktree.options") else { return Options() }
        var o = Options()
        o.repos = (r["repos"] as? [[String: Any]] ?? []).compactMap {
            guard let path = $0["path"] as? String else { return nil }
            return ($0["name"] as? String ?? URL(fileURLWithPath: path).lastPathComponent, path)
        }
        o.agents = (r["agents"] as? [[String: Any]] ?? []).compactMap {
            guard let id = $0["id"] as? String else { return nil }
            return (id, $0["label"] as? String ?? id)
        }
        return o
    }

    private static func call(_ method: String, _ params: [String: Any],
                             timeout: TimeInterval = 10) -> Result<[String: Any], ScheduleError> {
        switch CoreSocketClient.call(method, params, timeout: timeout) {
        case .success(let r): return .success(r)
        case .failure(.rpc(_, let message)): return .failure(ScheduleError(message: message))
        case .failure(.unreachable): return .failure(ScheduleError(message: "seahelm-core is not answering"))
        case .failure(.malformed): return .failure(ScheduleError(message: "seahelm-core gave an unreadable answer"))
        }
    }
}

struct ScheduleError: Error, Equatable {
    let message: String
}
