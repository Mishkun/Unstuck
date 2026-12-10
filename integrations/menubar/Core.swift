import Foundation

struct Counts: Codable, Equatable {
    let blockers: Int
    let others: Int
    var partial: Bool = false
    enum CodingKeys: String, CodingKey { case blockers, others }
    static func parse(_ data: Data) throws -> Counts {
        let value = try JSONDecoder().decode(Counts.self, from: data)
        guard value.blockers >= 0, value.others >= 0 else { throw InboxError.invalidCounts }
        return value
    }
    var title: String { blockers > 0 ? "!\(blockers)" : others > 0 ? "\(others)" : "" }
}

enum InboxError: Error { case invalidCounts, unavailable }

struct WorkerCounts: Decodable {
    let status: String
    let counts: Counts?
    static func parse(_ data: Data) throws -> Counts {
        let response = try JSONDecoder().decode(WorkerCounts.self, from: data)
        guard ["ok", "partial"].contains(response.status), var counts = response.counts,
              counts.blockers >= 0, counts.others >= 0 else { throw InboxError.unavailable }
        counts.partial = response.status == "partial"
        return counts
    }
}

struct CountState {
    private(set) var lastGood: Counts?
    private(set) var available = false
    mutating func update(_ counts: Counts?) {
        available = counts != nil
        if let counts { lastGood = counts }
    }
    var title: String { available ? (lastGood!.partial ? (lastGood!.title.isEmpty ? "?" : lastGood!.title + "+") : lastGood!.title) : "?" }
    var description: String {
        if available, let c = lastGood {
            if c.partial {
                return "Async Inbox partially available: at least \(c.blockers) unread blockers, \(c.others) other unread items. Some sources unavailable. Open Inbox."
            }
            return "Async Inbox: \(c.blockers) unread blockers, \(c.others) other unread items. Open Inbox."
        }
        let previous = lastGood.map { " Last known\($0.partial ? " (partial)" : ""): \($0.blockers) blockers, \($0.others) others." } ?? ""
        return "Async Inbox unavailable.\(previous) Open Inbox."
    }
}
