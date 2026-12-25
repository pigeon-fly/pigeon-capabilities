import XCTest

@testable import Pigeon

final class SignInTests: XCTestCase {
    /// RFC 7636, appendix B.
    func testPKCE() {
        let pkce = PKCE(verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
        XCTAssertEqual(pkce.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
        let bytes: [UInt8] = [
            116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212,
            37, 77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
        ]
        XCTAssertEqual(Base64URL.encode(Data(bytes)), pkce.verifier)
        XCTAssertEqual(Base64URL.decode(pkce.verifier), Data(bytes))
    }

    func testAVerifierIsFreshAndLongEnough() {
        XCTAssertEqual(PKCE().verifier.count, 43)
        XCTAssertNotEqual(PKCE().verifier, PKCE().verifier)
    }

    func testTheCallback() throws {
        let origin = try XCTUnwrap(URL(string: "https://home.example.test"))
        XCTAssertEqual(
            origin.at(OAuth.callbackPath).absoluteString,
            "https://home.example.test/_pigeon/oauth/callback")

        func code(_ query: String) throws -> String {
            try OAuth.code(in: origin.at("\(OAuth.callbackPath)?\(query)"), state: "s1")
        }
        XCTAssertEqual(try code("code=c1&state=s1"), "c1")
        XCTAssertThrowsError(try code("code=c1&state=s2"))
        XCTAssertThrowsError(try code("code=c1"))
        XCTAssertThrowsError(try code("state=s1"))
        XCTAssertThrowsError(try code("error=access_denied&state=s1")) { error in
            XCTAssertEqual(error as? Failure, .problems(["access_denied"]))
        }
    }

    func testAFormEscapesWhatAFormWouldRead() {
        XCTAssertEqual(
            String(decoding: OAuth.form(["b": "x+y&z=1 é", "a": "-._~"]), as: UTF8.self),
            "a=-._~&b=x%2By%26z%3D1%20%C3%A9")
    }

    /// The delegates' methods are found by their Objective-C names. One that does not match is
    /// only a compiler warning, and is then never called.
    func testTheDelegatesAnswerWhatTheSystemAsks() {
        XCTAssertTrue(
            HTTP.NoRedirects().responds(
                to: NSSelectorFromString(
                    "URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:")))
        XCTAssertTrue(
            NotificationTaps().responds(
                to: NSSelectorFromString(
                    "userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:"))
        )
        XCTAssertTrue(
            NotificationTaps().responds(
                to: NSSelectorFromString(
                    "userNotificationCenter:willPresentNotification:withCompletionHandler:")))
    }

    func testAPushNamesItsCard() {
        let alert = ["alert": ["title": "Approval waiting"]]
        XCTAssertEqual(NotificationTaps.card(in: ["aps": alert, "card": "00aa"]), "00aa")
        XCTAssertNil(NotificationTaps.card(in: ["aps": alert]))
        XCTAssertNil(NotificationTaps.card(in: ["aps": alert, "card": 7]))
    }

    func testTheEnvironmentIsReadFromAProfile() {
        func profile(_ value: String) -> Data {
            let plist = """
                <?xml version="1.0" encoding="UTF-8"?>
                <plist version="1.0"><dict><key>Entitlements</key><dict>
                <key>aps-environment</key><string>\(value)</string></dict></dict></plist>
                """
            return Data([0x30, 0x82, 0xFF]) + Data(plist.utf8) + Data([0x00, 0xFF])
        }
        XCTAssertEqual(Push.profileEnvironment(in: profile("production")), "production")
        XCTAssertEqual(Push.profileEnvironment(in: profile("development")), "development")
        XCTAssertNil(Push.profileEnvironment(in: profile("other")))
        XCTAssertNil(Push.profileEnvironment(in: Data()))
    }
}
