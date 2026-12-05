import XCTest
@testable import Airhand

final class GameTests: XCTestCase {
    func testPadButtonsTriggersAndSticksMakeUpThePad() {
        let out = GameOutput()
        var states: [PadState] = []
        var events: [JSON] = []
        out.pad = { states.append($0) }
        out.send = { events += $0 }

        out.press("pad:a")
        XCTAssertEqual(states.last, PadState(buttons: XInput.a))
        out.press("pad:lt")
        XCTAssertEqual(states.last, PadState(buttons: XInput.a, leftTrigger: 255))
        out.press("pad:a")
        out.release("pad:a")
        XCTAssertEqual(states.count, 2)
        out.release("pad:a")
        XCTAssertEqual(states.last, PadState(leftTrigger: 255))

        let stick = NSObject()
        out.stick(stick, side: "left", x: 0, y: 1)
        XCTAssertEqual(states.last, PadState(leftTrigger: 255, leftY: 32767))
        out.stick(stick, side: "left", x: 0, y: 0)
        XCTAssertEqual(states.last, PadState(leftTrigger: 255))
        out.stick(stick, side: "right", x: -1, y: 0)
        XCTAssertEqual(states.last, PadState(leftTrigger: 255, rightX: -32768))

        out.releaseAll()
        XCTAssertEqual(states.last, PadState())
        let n = states.count
        out.releaseAll()
        XCTAssertEqual(states.count, n)

        out.press("KeyW")
        XCTAssertEqual(states.count, n)
        XCTAssertEqual(events.count, 1)
        XCTAssertTrue(events.allSatisfy { $0.str("type") == "key" })
    }

    func testStickKinds() {
        var s = GameItem(kind: .stick, x: 0.5, y: 0.5, size: 150, keys: GameItem.wasd, sprint: "ShiftLeft")
        XCTAssertFalse(s.usesPad)
        XCTAssertEqual(s.stickKind, "wasd")
        s.stickKind = "left"
        XCTAssertEqual(s.analog, "left")
        XCTAssertNil(s.sprint)
        XCTAssertTrue(s.usesPad)
        s.sprint = "pad:ls"
        s.stickKind = "right"
        XCTAssertEqual(s.sprint, "pad:ls")
        s.stickKind = "dpad"
        XCTAssertEqual(s.keys, GameItem.dpad)
        XCTAssertNil(s.analog)
        XCTAssertNil(s.sprint)
        XCTAssertTrue(s.usesPad)
        XCTAssertEqual(GameItem.padButton("pad:lt"), "lt")
        XCTAssertNil(GameItem.padButton("pad:zz"))
        XCTAssertNil(GameItem.padButton("KeyA"))
        XCTAssertEqual(GameItem.keyLabel("pad:guide", os: .windows), "Xbox")
    }

    func testGamepadTemplateRoundTripsAndOldLayoutsStillLoad() throws {
        let l = GameTemplates.gamepad()
        XCTAssertTrue(l.usesPad)
        XCTAssertFalse(GameTemplates.shooter().usesPad)
        XCTAssertEqual(l.items.filter { $0.analog != nil }.count, 2)
        let back = try JSONDecoder().decode(GameLayout.self, from: JSONEncoder().encode(l))
        XCTAssertEqual(back, l)

        let old = """
        {"id":"\(UUID().uuidString)","kind":"stick","x":0.2,"y":0.7,"size":150,"keys":["KeyW","KeyA","KeyS","KeyD"],
         "label":"","toggle":false,"look":false,"floating":true}
        """
        let item = try JSONDecoder().decode(GameItem.self, from: Data(old.utf8))
        XCTAssertNil(item.analog)
        XCTAssertEqual(item.stickKind, "wasd")
    }
}
