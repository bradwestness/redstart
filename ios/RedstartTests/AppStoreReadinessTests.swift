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
        let info = try XCTUnwrap(Bundle.main.infoDictionary)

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
}
