import XCTest
@testable import seahelm

final class ScheduleModelTests: XCTestCase {
    func testPresetsRoundTripThroughCron() {
        let cases: [(String, ScheduleTiming)] = [
            ("30 9 * * *", .daily(hour: 9, minute: 30)),
            ("0 18 * * 1-5", .weekdays(hour: 18, minute: 0)),
            ("5 7 * * 0", .weekly(weekday: 0, hour: 7, minute: 5)),
            ("0 9 15 * *", .monthly(day: 15, hour: 9, minute: 0)),
        ]
        for (cron, timing) in cases {
            XCTAssertEqual(ScheduleTiming(cron: cron, at: nil), timing, cron)
            XCTAssertEqual(timing.cron, cron)
            XCTAssertNil(timing.at)
        }
    }

    func testCronThePresetsCannotSayIsAdvanced() {
        for cron in ["*/15 * * * *", "0 9 * * 1,3", "0 9 1 1 *", "0 9 * * MON", "0 9 * * 7", "0 25 * * *", "0 9 * *"] {
            XCTAssertEqual(ScheduleTiming(cron: cron, at: nil), .cron(cron), cron)
        }
        XCTAssertEqual(ScheduleTiming.cron(" 0 9 * * 1,3 ").cron, "0 9 * * 1,3")
    }

    func testOnceSendsAtAndNoCron() {
        let timing = ScheduleTiming(cron: nil, at: "2026-12-10 15:00")
        XCTAssertEqual(timing, .once(at: "2026-12-10 15:00"))
        XCTAssertNil(timing.cron)
        XCTAssertEqual(timing.at, "2026-12-10 15:00")
    }

    func testAtStringIsLocalAndRoundTrips() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        let date = ScheduleTiming.date(fromAt: "2026-03-04 05:06", calendar: calendar)!
        XCTAssertEqual(ScheduleTiming.atString(from: date, calendar: calendar), "2026-03-04 05:06")
    }

    func testParamsLeaveOutAbsentKeys() {
        var job = ScheduleJob(name: "deps", cron: nil, at: "2026-12-10 15:00", brief: "check", enabled: true)
        var p = job.params
        XCTAssertNil(p["cron"])
        XCTAssertEqual(p["at"] as? String, "2026-12-10 15:00")
        XCTAssertNil(p["repo"])
        XCTAssertNil(p["agent"])
        XCTAssertEqual(p["kind"] as? String, "research")

        job.kind = .project
        job.repo = "/w/app"
        job.cron = "0 9 * * *"
        p = job.params
        XCTAssertEqual(p["cron"] as? String, "0 9 * * *")
        XCTAssertNil(p["at"])
        XCTAssertEqual(p["repo"] as? String, "/w/app")
        XCTAssertNil(p["agent"])
    }

    func testNameValidation() {
        XCTAssertTrue(ScheduleJob.isValidName("weekly-deps_2"))
        XCTAssertFalse(ScheduleJob.isValidName(""))
        XCTAssertFalse(ScheduleJob.isValidName("has space"))
        XCTAssertFalse(ScheduleJob.isValidName("周报"))
    }

    func testListingDecodes() {
        let listing = ScheduleListing(json: [
            "schedules": [[
                "name": "fix", "cron": "0 9 * * *", "brief": "b", "enabled": true,
                "budget": ["max_minutes": 45, "pause_above_usage": 80.0],
                "kind": "project", "repo": "/w/app", "status": "unconfirmed",
                "when_text": "every day at 09:00", "next_run": NSNull(), "running": false,
                "last_run": ["started": 1_700_000_000.0, "finished": true, "ok": false, "timed_out": true,
                             "worktree_path": "/w/app-x", "pane_session_key": "s", "summary": "did"],
            ]],
            "invalid": [["index": 2, "name": NSNull()]],
            "first_mate": ["running": false, "paused": false],
        ])
        let job = listing.jobs[0]
        XCTAssertEqual(job.kind, .project)
        XCTAssertEqual(job.maxMinutes, 45)
        XCTAssertEqual(job.status, "unconfirmed")
        XCTAssertNil(job.nextRun)
        XCTAssertEqual(job.lastRun?.timedOut, true)
        XCTAssertEqual(job.lastRun?.worktreePath, "/w/app-x")
        XCTAssertEqual(listing.invalid, ["#2"])
        XCTAssertFalse(listing.firstMateRunning)
    }
}
