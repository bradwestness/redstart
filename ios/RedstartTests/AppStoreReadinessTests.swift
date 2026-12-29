import Foundation
import XCTest

final class AppStoreReadinessTests: XCTestCase {
    func testPrivacyManifestIsBundledAndValid() throws {
        let url = try XCTUnwrap(
            Bundle.main.url(forResource: "PrivacyInfo", withExtension: "xcprivacy"),
            "PrivacyInfo.xcprivacy must be bundled in Redstart.app for App Store Connect"
        )
        let data = try Data(contentsOf: url)
        let plist = try XCTUnwrap(
            try PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any],
            "PrivacyInfo.xcprivacy must parse as a plist dictionary"
        )

        XCTAssertEqual(plist["NSPrivacyTracking"] as? Bool, false)
        XCTAssertEqual((plist["NSPrivacyCollectedDataTypes"] as? [Any])?.isEmpty, true)

        let accessedApis = try XCTUnwrap(plist["NSPrivacyAccessedAPITypes"] as? [[String: Any]])
        let userDefaultsEntry = accessedApis.first {
            ($0["NSPrivacyAccessedAPIType"] as? String) == "NSPrivacyAccessedAPICategoryUserDefaults"
        }
        let reasons = try XCTUnwrap(userDefaultsEntry?["NSPrivacyAccessedAPITypeReasons"] as? [String])
        XCTAssertTrue(reasons.contains("CA92.1"), "UserDefaults access must declare reason CA92.1")
    }

    func testRequiredInfoPlistDeclarationsArePresent() throws {
        let infoUrl = try XCTUnwrap(
            Bundle.main.url(forResource: "Info", withExtension: "plist"),
            "Info.plist must be bundled in Redstart.app"
        )
        let infoData = try Data(contentsOf: infoUrl)
        let info = try XCTUnwrap(
            try PropertyListSerialization.propertyList(from: infoData, options: [], format: nil) as? [String: Any],
            "Info.plist must parse as a plist dictionary"
        )

        for key in [
            "NSCameraUsageDescription",
            "NSMicrophoneUsageDescription",
            "NSSpeechRecognitionUsageDescription",
            "NSPhotoLibraryUsageDescription",
            "NSLocalNetworkUsageDescription",
        ] {
            let value = (info[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            XCTAssertFalse(value.isEmpty, "Info.plist must declare non-empty \(key)")
        }

        let urlTypes = try XCTUnwrap(info["CFBundleURLTypes"] as? [[String: Any]])
        let schemes = urlTypes.flatMap { $0["CFBundleURLSchemes"] as? [String] ?? [] }
        XCTAssertTrue(schemes.contains("redstart"), "CFBundleURLTypes must register the redstart:// scheme")

        let ipadOrientations = Set(info["UISupportedInterfaceOrientations~ipad"] as? [String] ?? [])
        XCTAssertEqual(
            ipadOrientations,
            Set([
                "UIInterfaceOrientationPortrait",
                "UIInterfaceOrientationPortraitUpsideDown",
                "UIInterfaceOrientationLandscapeLeft",
                "UIInterfaceOrientationLandscapeRight",
            ]),
            "iPad target must declare all 4 orientations for multitasking validation"
        )
    }

    func testDynamicRedstartCoreFrameworkIsEmbeddedInAppBundle() throws {
        let frameworksUrl = try XCTUnwrap(
            Bundle.main.privateFrameworksURL,
            "Redstart.app must have a Frameworks directory"
        )
        let coreBinary = frameworksUrl
            .appendingPathComponent("RedstartCore.framework", isDirectory: true)
            .appendingPathComponent("RedstartCore")
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: coreBinary.path),
            "RedstartCore.framework must be embedded inside Redstart.app/Frameworks so physical devices do not crash with DYLD Library missing"
        )
    }
}
