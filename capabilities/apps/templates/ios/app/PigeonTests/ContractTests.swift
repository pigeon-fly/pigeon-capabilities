import SwiftUI
import XCTest

@testable import Pigeon

/// The contract's fixtures, the same files the server's tests hold its answers to.
final class ContractTests: XCTestCase {
    /// In this repository's `capabilities/`, six folders up from this file's own path.
    private static let fixtures = (0..<6)
        .reduce(URL(filePath: #filePath)) { at, _ in at.deletingLastPathComponent() }
        .appending(path: "web/console/fixtures/contract")

    private func fixture(_ name: String) throws -> Data {
        try Data(contentsOf: Self.fixtures.appending(path: "\(name).json"))
    }

    func testEveryFixtureDecodes() throws {
        let names = try FileManager.default
            .contentsOfDirectory(at: Self.fixtures, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "json" }
            .map { $0.deletingPathExtension().lastPathComponent }
        XCTAssertTrue(
            Set(names).isSuperset(of: ["manifest", "panel_read", "approvals", "begin", "problems"]))
        for name in names {
            let data = try fixture(name)
            switch name {
            case "manifest": let _: Contract.Manifest = try API.answer(data)
            case "panel_read": let _: Contract.PanelRead = try API.answer(data)
            case "approvals": let _: Contract.Cards = try API.answer(data)
            case "begin": let _: Contract.ApprovalBegin = try API.answer(data)
            case "finish", "reject", "decided": let _: Contract.Decided = try API.answer(data)
            case "devices", "registered": let _: Contract.Registered = try API.answer(data)
            case "problems":
                XCTAssertThrowsError(try API.answer(data) as Contract.Manifest) { error in
                    guard case Failure.problems(let messages) = error else {
                        return XCTFail("\(error)")
                    }
                    XCTAssertFalse(messages.isEmpty)
                }
            default: XCTFail("\(name).json has no type here")
            }
        }
    }

    func testThePanelFixtureHasEveryBlockAndNoneIsUnknown() throws {
        let read: Contract.PanelRead = try API.answer(fixture("panel_read"))
        XCTAssertFalse(read.blocks.isEmpty)
        for block in read.blocks {
            if case .unknown(let type) = block { XCTFail("unknown block \(type)") }
        }
    }

    func testABeginAnswerIsBase64url() throws {
        let begin: Contract.ApprovalBegin = try API.answer(fixture("begin"))
        XCTAssertNotNil(Base64URL.decode(begin.challenge))
        XCTAssertEqual(begin.allow.compactMap(Base64URL.decode).count, begin.allow.count)
        XCTAssertFalse(begin.rpId.isEmpty)
    }

    func testABlockOrToneFromALaterVersionIsUnknown() throws {
        let block = try JSONDecoder().decode(
            Contract.Drawn.self, from: Data(#"{"type":"map","pins":[1,2]}"#.utf8))
        XCTAssertEqual(block, .unknown("map"))
        let value = try JSONDecoder().decode(
            Contract.Value.self, from: Data(#"{"text":"x","tone":"loud"}"#.utf8))
        XCTAssertEqual(value.tone, .unknown)
    }

    func testAnAnswerThatIsNotTheContractIsAFailure() {
        XCTAssertThrowsError(
            try API.answer(Data("<html>".utf8), status: 502) as Contract.Manifest
        ) { error in
            XCTAssertEqual(error as? Failure, .unexpected("HTTP 502"))
        }
    }

    /// Draws every block of the fixture, and one of no known type; the pictures are kept with
    /// the results, light and dark.
    @MainActor
    func testEveryBlockDraws() throws {
        let read: Contract.PanelRead = try API.answer(fixture("panel_read"))
        let blocks = read.blocks + [.unknown("map")]
        let page = VStack(spacing: 16) {
            ForEach(blocks.indices, id: \.self) { BlockCard(block: blocks[$0]) }
        }
        .padding()
        .frame(width: 390)
        .background(Tokens.background)

        for style in [UIUserInterfaceStyle.light, .dark] {
            let host = UIHostingController(rootView: page)
            let size = host.sizeThatFits(in: CGSize(width: 390, height: 10_000))
            XCTAssertGreaterThan(size.height, 400)
            let window = UIWindow(windowScene: try scene())
            window.frame = CGRect(origin: .zero, size: size)
            window.overrideUserInterfaceStyle = style
            window.rootViewController = host
            window.isHidden = false
            window.layoutIfNeeded()
            // Charts draw after the first layout.
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.5))
            let picture = UIGraphicsImageRenderer(size: size).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            window.isHidden = true
            let kept = XCTAttachment(image: picture)
            kept.name = style == .dark ? "blocks-dark" : "blocks-light"
            kept.lifetime = .keepAlways
            add(kept)
        }
    }

    /// The host app's scene, which can connect a moment after the tests start.
    @MainActor
    private func scene() throws -> UIWindowScene {
        for _ in 0..<50 {
            let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            if let scene = scenes.first { return scene }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        }
        throw XCTSkip("the host app has no window scene")
    }
}
