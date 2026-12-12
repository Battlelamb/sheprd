import Foundation
import Testing
@testable import SheprdRemoteCore

struct LiveDeviceTests {
    @Test func optionalDeviceSessions() throws {
        let json = #"{"computer":"Studio","fingerprint":"a","connected":true,"waiting":0,"workspaces":[]}"#
        #expect(try JSONDecoder().decode(Home.self, from: Data(json.utf8)).simulators == nil)
        let row = #"{"id":"d","pane":"p","label":"Pixel","ios":false,"managed":false}"#
        let device = try JSONDecoder().decode(LiveDevice.self, from: Data(row.utf8))
        #expect(!device.managed)
        #expect(device.canType("Cedar 1"))
        #expect(!device.canType("test;command"))
        #expect(!device.canType(String(repeating: "x", count: 513)))
    }

    @Test func swipeAndTapCoordinates() throws {
        let size = CGSize(width: 100, height: 200)
        let swipe = try #require(DeviceAction.gesture(from: CGPoint(x: 0, y: 200), to: CGPoint(x: 100, y: 0), size: size))
        #expect(swipe.kind == "swipe")
        #expect(swipe.end_x == 9999 && swipe.y == 9999 && swipe.x == 0)
        #expect(DeviceAction.gesture(from: .zero, to: .zero, size: size)?.kind == "tap")
        #expect(DeviceAction.gesture(from: .zero, to: CGPoint(x: 105, y: 4), size: size) == nil)
        #expect(String(decoding: try JSONEncoder().encode(swipe), as: UTF8.self).contains("end_x"))
    }
}
