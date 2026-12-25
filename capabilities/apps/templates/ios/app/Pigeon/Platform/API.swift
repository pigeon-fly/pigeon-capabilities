import Foundation

/// What every shape of the contract is.
typealias ContractShape = Decodable & Equatable & Sendable

/// The contract's calls (docs/apps.md, "The contract"). Every answer is `{"ok"}` or
/// `{"problems"}`; the problems are shown in the server's words.
struct API: Sendable {
    let origin: URL
    let keeper: TokenKeeper

    func manifest() async throws -> Contract.Manifest {
        try await call("manifest")
    }

    func read(space: String, panel: String) async throws -> Contract.PanelRead {
        try await call("read", ["space": space, "panel": panel])
    }

    func cards() async throws -> [Contract.Card] {
        let answer: Contract.Cards = try await call("approvals")
        return answer.cards
    }

    func beginApproval(_ card: String) async throws -> Contract.ApprovalBegin {
        try await call("approvals/begin", ["id": card])
    }

    func finishApproval(_ card: String, _ assertion: Assertion) async throws -> String {
        struct Body: Encodable {
            let id: String
            let assertion: Assertion
        }
        let answer: Contract.Decided = try await call(
            "approvals/finish", Body(id: card, assertion: assertion))
        return answer.status
    }

    func reject(_ card: String) async throws -> String {
        let answer: Contract.Decided = try await call("approvals/reject", ["id": card])
        return answer.status
    }

    func registerDevice(token: String, environment: String) async throws {
        let _: Contract.Registered = try await call(
            "devices", ["token": token, "environment": environment])
    }

    func removeDevice() async throws {
        let _: Contract.Registered = try await call("devices/remove", [String: String]())
    }

    // MARK: One call

    private func call<T: ContractShape>(_ path: String) async throws -> T {
        try await send(empty(path))
    }

    private func call<T: ContractShape, B: Encodable>(_ path: String, _ body: B) async throws -> T {
        var request = empty(path)
        request.httpMethod = "POST"
        request.httpBody = try JSONEncoder().encode(body)
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        return try await send(request)
    }

    private func empty(_ path: String) -> URLRequest {
        var request = URLRequest(url: origin.at("/_pigeon/app/v1/\(path)"))
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        return request
    }

    /// Sends `request` with the access token, and once more with a new one after a 401.
    private func send<T: ContractShape>(_ request: URLRequest) async throws -> T {
        var request = request
        let token = try await keeper.access()
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        var (data, status) = try await HTTP.send(request)
        if status == 401 {
            let fresh = try await keeper.access(replacing: token)
            request.setValue("Bearer \(fresh)", forHTTPHeaderField: "Authorization")
            (data, status) = try await HTTP.send(request)
            if status == 401 { throw Failure.signedOut }
        }
        return try Self.answer(data, status: status)
    }

    /// What an answer holds, or its problems thrown.
    static func answer<T: ContractShape>(_ data: Data, status: Int = 200) throws -> T {
        guard let answer = try? JSONDecoder().decode(Contract.Answer<T>.self, from: data) else {
            throw Failure.unexpected("HTTP \(status)")
        }
        switch answer {
        case .ok(let value): return value
        case .problems(let problems): throw Failure.problems(problems.map(\.message))
        }
    }
}
