import AVFoundation
import Metal
import UIKit
import XCTest
@testable import Airhand

final class RivTests: XCTestCase {
    func testRivDesktopAndRetainedVideo() throws {
        guard MTLCreateSystemDefaultDevice() != nil else { throw XCTSkip("requires Metal") }
        let records = [
            "AAAAAAAAACoBQAEAAB4E+Aau1wAAAAEAAAAAAQAAAAEDADSfOSUf6rJk6Ift0EERAAAIhMA9+3fWGD6UAjAoNLFMSWQ54vWnDwwEf6nbgQEAAAA8lFdj",
            "AAAAAgAAAAEGAMAAgACAAIAAAAAAAAAAAAAAAAABZ0LQC4xoIESAeEQjUAAAAAFozjyAAAAAAWW4AAQJ///4eigACCR5MXJycnJycnWLrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrqSuuuuuuv5jEvzQ==",
            "AAAAAwAAAAEGAMAAgACAAIAAAAACAQAAACYAAAACAQAE7+X+FzL3z5KC5cFBEQAAAAFBHfQP6el1gpgVKO61Abwt/oM=",
            "AAAABAAAAAMBAAAAAwAAHDa+iBkU1c8=",
        ]
        var canvas: RivCanvas?
        var units = 0
        for (i, data) in records.enumerated() {
            let p = VideoPacket(seq: UInt32(i + 1), key: i == 0, codec: .riv, width: 320, height: 256,
                                ptsUs: Int64(i) * 40_000, data: try XCTUnwrap(Data(base64Encoded: data)), offset: 0) {}
            if canvas == nil { canvas = RivCanvas(p) }
            let frame = try XCTUnwrap(canvas?.apply(p, mask: 16) { inner in
                units += 1
                XCTAssertEqual(inner.codec, .h264)
                XCTAssertTrue(inner.key)
                XCTAssertEqual(inner.width, 128)
                XCTAssertEqual(inner.height, 128)
                XCTAssertEqual(VideoDecoder.parameterSets(inner).count, 2)
                var result: CVPixelBuffer?
                CVPixelBufferCreate(nil, 128, 128, kCVPixelFormatType_32BGRA, nil, &result)
                return result
            })
            XCTAssertEqual(canvas?.hasVideo, i == 1 || i == 2)
            XCTAssertEqual(CVPixelBufferGetWidth(frame), 320)
            XCTAssertEqual(CVPixelBufferGetHeight(frame), 256)
        }
        XCTAssertEqual(units, 1)
    }
}
