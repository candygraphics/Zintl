import XCTest

@MainActor
final class NarrowRowTests: ZintlUITestCase {
  /// Verifies a growing field leaves a trailing icon button its minimum width.
  func testGrowingFieldLeavesButtonItsMinimum() throws {
    try launch(scenario: "narrow-row")
    try assertButton("grow-button", keepsItsWidthBeside: "grow-field")
  }

  /// Verifies a full-width field leaves a trailing icon button its minimum width.
  func testFullWidthFieldLeavesButtonItsMinimum() throws {
    try launch(scenario: "narrow-row")
    try assertButton("fill-button", keepsItsWidthBeside: "fill-field")
  }

  /// Verifies a growing field leaves a titled button its whole title.
  func testGrowingFieldLeavesTitledButtonItsTitle() throws {
    try launch(scenario: "narrow-row")
    try assertButton("titled-button", keepsItsWidthBeside: "titled-field", minimum: 60)
  }

  /// Verifies a grid's last column keeps its button's width beside a full-width field.
  func testGridLastColumnKeepsButtonWidth() throws {
    try launch(scenario: "narrow-row")
    try assertButton("grid-button", keepsItsWidthBeside: "grid-field")
  }

  /// Checks that `button` is at least `minimum` wide and sits after `field` without overlapping it.
  private func assertButton(
    _ button: String,
    keepsItsWidthBeside field: String,
    minimum: CGFloat = 24,
    file: StaticString = #filePath,
    line: UInt = #line
  ) throws {
    let field = app.textFields[field]
    let button = app.buttons[button]
    XCTAssertTrue(field.waitToExist(timeout: 2), file: file, line: line)
    XCTAssertTrue(button.waitToExist(timeout: 2), file: file, line: line)
    XCTAssertGreaterThanOrEqual(button.frame.width, minimum, file: file, line: line)
    XCTAssertGreaterThanOrEqual(button.frame.minX, field.frame.maxX, file: file, line: line)
    XCTAssertGreaterThanOrEqual(field.frame.width, 60, file: file, line: line)
  }
}
