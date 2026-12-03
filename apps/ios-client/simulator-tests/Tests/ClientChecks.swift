import XCTest

final class ClientChecks: XCTestCase {
    let app = XCUIApplication(bundleIdentifier: "labs.atipiu.piulink.ios")

    override func setUpWithError() throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .landscapeLeft
        if name.contains("testPairingAndApplicationLibrary") { app.launchEnvironment["PIULINK_QA_AUDIO"] = "1" }
        app.launch()
        XCTAssertTrue(app.buttons["Settings"].waitForExistence(timeout: 20))
    }

    func testDiagnosticsCancel() {
        openDiagnostics()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 10), app.debugDescription)
        XCTAssertTrue(alert.buttons["上传"].exists)
        alert.buttons["取消"].tap()
        XCTAssertFalse(alert.exists)
    }

    func testManualHostCancel() {
        let tile = app.buttons["Add host"].firstMatch
        XCTAssertTrue(tile.waitForExistence(timeout: 10))
        tile.tap()
        XCTAssertTrue(app.alerts.firstMatch.textFields.firstMatch.waitForExistence(timeout: 10))
        XCTAssertFalse(app.alerts.buttons["OK"].isEnabled)
        app.alerts.buttons["Cancel"].tap()
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    func testKeyMappingPickerBackAndDone() {
        app.buttons["Settings"].tap()
        let open = app.buttons["piulink.keyMappings.open"]
        let drawer = app.scrollViews.containing(.button, identifier: "piulink.keyMappings.open").firstMatch
        XCTAssertTrue(drawer.waitForExistence(timeout: 10))
        for _ in 0..<12 where !open.isHittable { drawer.swipeUp() }
        XCTAssertTrue(open.isHittable, app.debugDescription)
        open.tap()

        let editor = app.navigationBars["键盘按键映射"]
        let addMapping = editor.buttons["piulink.keyMappings.add"]
        XCTAssertTrue(addMapping.waitForExistence(timeout: 10))
        addMapping.tap()
        let sourcePicker = app.navigationBars["选择本地按键"]
        XCTAssertTrue(sourcePicker.waitForExistence(timeout: 10))
        let snapshot = XCTAttachment(screenshot: app.screenshot())
        snapshot.name = "Hardware key source picker"
        snapshot.lifetime = .keepAlways
        add(snapshot)
        let back = sourcePicker.buttons.firstMatch
        XCTAssertTrue(back.isHittable)
        back.tap()

        let done = editor.buttons["piulink.keyMappings.done"]
        XCTAssertTrue(done.waitForExistence(timeout: 10))
        done.tap()
        XCTAssertTrue(open.waitForExistence(timeout: 10))
        XCTAssertFalse(editor.exists)
    }

    func testEditVideoSizeAndCancel() {
        app.buttons["Settings"].tap()
        app.buttons["720p"].tap()
        let size = app.buttons["piulink.videoSize"]
        XCTAssertTrue(size.waitForExistence(timeout: 10))
        size.tap()
        let dialog = app.alerts["Custom Video Resolution"]
        XCTAssertTrue(dialog.waitForExistence(timeout: 5))
        XCTAssertEqual(dialog.textFields.element(boundBy: 0).value as? String, "1280")
        XCTAssertEqual(dialog.textFields.element(boundBy: 1).value as? String, "720")
        dialog.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["720p"].isSelected)
        size.tap()
        dialog.buttons["OK"].tap()
        XCTAssertFalse(dialog.exists)
        XCTAssertTrue(app.buttons["Custom"].isSelected)
        XCTAssertEqual(size.value as? String, "1280 x 720")
    }

    func testSettingsPersist() {
        app.buttons["Settings"].tap()
        let p720 = app.buttons["720p"]
        let fps = app.buttons["30 FPS"]
        XCTAssertTrue(p720.waitForExistence(timeout: 10), app.debugDescription)
        p720.tap()
        fps.tap()
        app.terminate()
        app.launch()
        app.buttons["Settings"].tap()
        XCTAssertTrue(p720.waitForExistence(timeout: 15), app.debugDescription)
        XCTAssertTrue(p720.isSelected)
        XCTAssertTrue(fps.isSelected)
    }

    func testSharedRustClientPreferencePersists() {
        app.buttons["Settings"].tap()
        let control = app.switches["piulink.settings.sharedRustClient"]
        let drawer = app.scrollViews.containing(.switch, identifier: "piulink.settings.sharedRustClient").firstMatch
        XCTAssertTrue(drawer.waitForExistence(timeout: 10))
        for _ in 0..<12 where !control.isHittable { drawer.swipeUp() }
        XCTAssertTrue(control.isHittable)
        let initial = control.value as? String
        control.tap()
        let selected = control.value as? String
        XCTAssertNotEqual(initial, selected)

        app.terminate()
        app.launch()
        app.buttons["Settings"].tap()
        XCTAssertTrue(drawer.waitForExistence(timeout: 10))
        for _ in 0..<12 where !control.isHittable { drawer.swipeUp() }
        XCTAssertEqual(control.value as? String, selected)
        control.tap()
    }

    func testSettingsControls() {
        app.buttons["Settings"].tap()
        let controls = app.segmentedControls
        XCTAssertGreaterThanOrEqual(controls.count, 10)
        var checked: [String] = []
        for index in 0..<controls.count {
            let control = controls.element(boundBy: index)
            let choices = control.buttons.allElementsBoundByIndex
            guard let original = choices.first(where: { $0.isSelected }) else { continue }
            // Scroll inside the settings drawer, keeping the host list stationary.
            for _ in 0..<12 where !original.isHittable {
                let pane = app.scrollViews.containing(.segmentedControl, identifier: nil).firstMatch
                guard pane.exists else { break }
                pane.swipeUp()
            }
            guard original.isHittable else { continue }
            for choice in choices where choice.isHittable && choice.isEnabled && !choice.isSelected {
                let name = choice.label
                choice.tap()
                let alert = app.alerts.firstMatch
                if alert.exists {
                    if alert.buttons["Cancel"].exists { alert.buttons["Cancel"].tap() }
                    else if alert.buttons["OK"].exists { alert.buttons["OK"].tap() }
                }
                if name != "Custom" { XCTAssertTrue(choice.isSelected, "Setting: " + name) }
                checked.append("\(index):\(name)")
            }
            if original.isHittable && !original.isSelected { original.tap() }
        }
        let output = XCTAttachment(string: checked.joined(separator: "\n"))
        output.name = "Settings options exercised"
        output.lifetime = .keepAlways
        add(output)
        XCTAssertGreaterThan(checked.count, 10)
    }
    func testUploadReceipt() {
        openDiagnostics()
        app.alerts.buttons["上传"].tap()
        XCTAssertTrue(app.alerts["上传成功"].waitForExistence(timeout: 30), app.debugDescription)
        app.alerts.buttons["好"].tap()
    }

    private func openDiagnostics() {
        app.buttons["More actions"].tap()
        app.buttons["Diagnostics"].firstMatch.tap()
    }

    func testPairingAndApplicationLibrary() throws {
        let label = "PiuLink Simulator Host"
        let host = app.staticTexts[label].firstMatch
        if !host.waitForExistence(timeout: 4) {
            let tile = app.buttons["Add host"].firstMatch
            tile.tap()
            let field = app.alerts.textFields.firstMatch
            field.tap()
            field.typeText("127.0.0.1")
            app.alerts.buttons["OK"].tap()
            XCTAssertTrue(host.waitForExistence(timeout: 25), app.debugDescription)
        }
        // Refresh a reachable Host that is already listed without presenting a connection failure.
        app.buttons["Add host"].firstMatch.tap()
        let duplicate = app.alerts.textFields.firstMatch
        XCTAssertTrue(duplicate.waitForExistence(timeout: 5))
        duplicate.tap()
        duplicate.typeText("127.0.0.1:47989")
        app.alerts.buttons["OK"].tap()
        let library = app.buttons["piulink.home.library"].firstMatch
        let ready = expectation(for: NSPredicate(format: "hittable == true"), evaluatedWith: library)
        wait(for: [ready], timeout: 15)
        XCTAssertFalse(app.alerts.firstMatch.exists)
        XCTAssertEqual(app.staticTexts.matching(identifier: label).count, 1)
        XCTAssertTrue(host.isHittable, "The exact added Host should be in view.")
        library.tap()
        let alert = app.alerts["Pairing"]
        XCTAssertTrue(alert.waitForExistence(timeout: 15))
        let message = alert.staticTexts.allElementsBoundByIndex.map(\.label).joined(separator: " ")
        let range = try XCTUnwrap(message.range(of: "[0-9]{4}", options: .regularExpression))
        var request = URLRequest(url: URL(string: "http://127.0.0.1:18589/pin")!)
        request.httpMethod = "POST"
        request.httpBody = Data(message[range].utf8)
        let response = expectation(description: "Host accepted the PIN")
        URLSession.shared.dataTask(with: request) { _, result, _ in
            XCTAssertEqual((result as? HTTPURLResponse)?.statusCode, 204)
            response.fulfill()
        }.resume()
        wait(for: [response], timeout: 15)
        let desktop = app.buttons["Desktop"].firstMatch
        XCTAssertTrue(desktop.waitForExistence(timeout: 30), app.debugDescription)
        desktop.tap()
        let connect = app.buttons["Launch App"].firstMatch
        XCTAssertTrue(connect.waitForExistence(timeout: 5))
        connect.tap()
        sleep(6)
        var sample = URLRequest(url: URL(string: "http://127.0.0.1:18589/sample")!)
        sample.httpMethod = "POST"
        let started = expectation(description: "Measure live desktop and audio")
        URLSession.shared.dataTask(with: sample) { _, result, _ in
            XCTAssertEqual((result as? HTTPURLResponse)?.statusCode, 202)
            started.fulfill()
        }.resume()
        wait(for: [started], timeout: 10)
        for frame in 1...10 {
            let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            shot.name = "Desktop stream sample " + String(frame)
            shot.lifetime = .keepAlways
            add(shot)
            if frame == 2 || frame == 4 {
                app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            }
            Thread.sleep(forTimeInterval: 2.5)
        }
        Thread.sleep(forTimeInterval: 1)
    }
}
