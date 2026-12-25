import XCTest

@testable import Pigeon

final class SettingsTests: XCTestCase {
    func testTheBundleHasItsSettings() {
        XCTAssertEqual(AppSettings.bundled.contract, Contract.version)
        XCTAssertFalse(AppSettings.bundled.name.isEmpty)
    }

    func testAnAppNobodySignsInToHasNoService() throws {
        let settings = try AppSettings.decode(
            Data(
                #"""
                {"contract":1,"space":"home-a","name":"Example","version":"0.1.0","build":7,
                 "source":"00","origin":null,"sign_in":false,"push":false}
                """#.utf8))
        XCTAssertEqual(settings.build, 7)
        XCTAssertNil(settings.origin)
        XCTAssertNil(settings.service)
    }

    func testAnAppWithSignInHasItsOrigin() throws {
        let settings = try AppSettings.decode(
            Data(
                #"""
                {"contract":1,"space":"home-a","name":"Zoë \"家\"","version":"1.2","build":7,
                 "source":"00","origin":"https://home.example.test","sign_in":true,"push":true}
                """#.utf8))
        XCTAssertEqual(settings.name, #"Zoë "家""#)
        XCTAssertTrue(settings.push)
        XCTAssertEqual(settings.service?.host(), "home.example.test")
    }
}
