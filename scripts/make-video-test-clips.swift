#!/usr/bin/env swift
// Makes the three clips of the picture test (docs/carplay-video.md, "Picture test"): original test patterns, raw
// H.264 (Annex B), 10 s at 30 frames a second, with the Mac's own encoder (VideoToolbox; nothing to install).
//
//   swift scripts/make-video-test-clips.swift ~/wcp-clips
//
// Clips never go into git or a package: a folder inside a git tree is refused.
// What each picture shows: a white border on the very edge and a yellow one 16 px in (cropping), a circle (wrong
// scale), corner letters, a colour bar, the frame number, and a block that moves one step to the right per frame
// (wrong order: it jumps back and forth).
import CoreGraphics
import CoreMedia
import CoreText
import CoreVideo
import Foundation
import VideoToolbox

let fps: Int32 = 30
let count = 300
struct Spec { let file: String; let w: Int; let h: Int; let b: Bool; let rate: Int }
let specs = [
    Spec(file: "wcp-clip1.h264", w: 800, h: 480, b: false, rate: 1_500_000),
    Spec(file: "wcp-clip2.h264", w: 1280, h: 720, b: false, rate: 2_500_000),
    Spec(file: "wcp-clip3.h264", w: 1280, h: 720, b: true, rate: 2_500_000),
]

func fail(_ m: String) -> Never {
    FileHandle.standardError.write("make-video-test-clips: \(m)\n".data(using: .utf8)!)
    exit(1)
}
func check(_ s: OSStatus, _ what: String) { if s != noErr { fail("\(what): error \(s)") } }

func draw(_ s: Spec, _ n: Int, into pb: CVPixelBuffer) {
    CVPixelBufferLockBaseAddress(pb, [])
    defer { CVPixelBufferUnlockBaseAddress(pb, []) }
    guard let c = CGContext(data: CVPixelBufferGetBaseAddress(pb), width: s.w, height: s.h, bitsPerComponent: 8,
        bytesPerRow: CVPixelBufferGetBytesPerRow(pb), space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue) else { fail("no drawing context") }
    let (w, h) = (CGFloat(s.w), CGFloat(s.h))
    let white = CGColor(red: 1, green: 1, blue: 1, alpha: 1), yellow = CGColor(red: 1, green: 0.85, blue: 0, alpha: 1)
    func text(_ t: String, _ size: CGFloat, _ x: CGFloat, _ y: CGFloat, centred: Bool = true) {
        let f = CTFontCreateWithName("Menlo-Bold" as CFString, size, nil)
        let a = [kCTFontAttributeName: f, kCTForegroundColorAttributeName: white] as CFDictionary
        let l = CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, t as CFString, a)!)
        c.textPosition = CGPoint(x: centred ? x - CTLineGetTypographicBounds(l, nil, nil, nil) / 2 : x, y: y)
        CTLineDraw(l, c)
    }
    c.setFillColor(CGColor(red: 0.08, green: 0.12, blue: 0.2, alpha: 1))
    c.fill(CGRect(x: 0, y: 0, width: w, height: h))
    c.setStrokeColor(white); c.setLineWidth(6)
    c.stroke(CGRect(x: 3, y: 3, width: w - 6, height: h - 6))
    c.setStrokeColor(yellow); c.setLineWidth(2)
    c.stroke(CGRect(x: 17, y: 17, width: w - 34, height: h - 34))
    let r = h * 0.36
    c.setStrokeColor(white); c.setLineWidth(4)
    c.strokeEllipse(in: CGRect(x: w / 2 - r, y: h / 2 - r, width: 2 * r, height: 2 * r))
    let m = h * 0.09
    text("TL", m, w * 0.08, h - 1.8 * m); text("TR", m, w * 0.92, h - 1.8 * m)
    text("BL", m, w * 0.08, m); text("BR", m, w * 0.92, m)
    text(String(format: "%03d", n), h * 0.26, w / 2, h * 0.44)
    text("\(s.w)x\(s.h) \(s.b ? "WITH" : "NO") B-FRAMES", h * 0.045, w / 2, h * 0.36)
    text("clip \(s.file.dropFirst(8).prefix(1))", h * 0.045, w / 2, h * 0.29)
    let colours: [(CGFloat, CGFloat, CGFloat)] = [(1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 1, 1), (1, 0, 1), (1, 1, 0)]
    for (i, k) in colours.enumerated() {
        c.setFillColor(CGColor(red: k.0, green: k.1, blue: k.2, alpha: 1))
        c.fill(CGRect(x: w * 0.04, y: h * (0.28 + 0.07 * CGFloat(i)), width: w * 0.07, height: h * 0.07))
    }
    // 60 steps across, one per frame
    c.setFillColor(yellow)
    let step = (w - 80) / 60
    c.fill(CGRect(x: 40 + step * CGFloat(n % 60), y: h * 0.17, width: step, height: h * 0.05))
}

final class Out { var data = Data(); var frames = 0; var last = CMTime.negativeInfinity; var reordered = 0; var error: OSStatus = noErr }

func append(_ sb: CMSampleBuffer, to o: Out) {
    let start = Data([0, 0, 0, 1])
    let info = (CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: false) as? [[CFString: Any]])?.first
    let key = !((info?[kCMSampleAttachmentKey_NotSync] as? Bool) ?? false)
    if key, let f = CMSampleBufferGetFormatDescription(sb) {
        for i in 0..<2 {
            var p: UnsafePointer<UInt8>?; var n = 0
            check(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(f, parameterSetIndex: i, parameterSetPointerOut: &p,
                parameterSetSizeOut: &n, parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil), "parameter set")
            o.data += start; o.data.append(p!, count: n)
        }
    }
    guard let b = CMSampleBufferGetDataBuffer(sb) else { return }
    var raw = Data(count: CMBlockBufferGetDataLength(b))
    raw.withUnsafeMutableBytes { check(CMBlockBufferCopyDataBytes(b, atOffset: 0, dataLength: $0.count, destination: $0.baseAddress!), "copy") }
    var i = 0
    while i + 4 <= raw.count {
        let n = raw[i..<i + 4].reduce(0) { $0 << 8 | Int($1) }
        guard i + 4 + n <= raw.count else { fail("damaged encoder output") }
        o.data += start; o.data += raw[i + 4..<i + 4 + n]
        i += 4 + n
    }
    let t = CMSampleBufferGetPresentationTimeStamp(sb)
    if t < o.last { o.reordered += 1 }
    o.last = t
    o.frames += 1
}

func make(_ s: Spec, _ dir: URL) {
    var made: VTCompressionSession?
    check(VTCompressionSessionCreate(allocator: nil, width: Int32(s.w), height: Int32(s.h), codecType: kCMVideoCodecType_H264,
        encoderSpecification: nil, imageBufferAttributes: nil, compressedDataAllocator: nil, outputCallback: nil, refcon: nil,
        compressionSessionOut: &made), "encoder")
    let v = made!
    for (k, x) in [
        (kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Main_AutoLevel as CFTypeRef),
        (kVTCompressionPropertyKey_AllowFrameReordering, s.b as CFTypeRef),
        (kVTCompressionPropertyKey_RealTime, false as CFTypeRef),
        (kVTCompressionPropertyKey_ExpectedFrameRate, fps as CFTypeRef),
        (kVTCompressionPropertyKey_MaxKeyFrameInterval, 60 as CFTypeRef),
        (kVTCompressionPropertyKey_AverageBitRate, s.rate as CFTypeRef),
    ] { check(VTSessionSetProperty(v, key: k, value: x), "\(k)") }
    let o = Out()
    for n in 0..<count {
        var pb: CVPixelBuffer?
        check(CVPixelBufferCreate(nil, s.w, s.h, kCVPixelFormatType_32BGRA,
            [kCVPixelBufferIOSurfacePropertiesKey: [:]] as CFDictionary, &pb), "pixel buffer")
        draw(s, n, into: pb!)
        check(VTCompressionSessionEncodeFrame(v, imageBuffer: pb!, presentationTimeStamp: CMTime(value: CMTimeValue(n), timescale: fps),
            duration: CMTime(value: 1, timescale: fps), frameProperties: nil, infoFlagsOut: nil) { st, _, sb in
            if st == noErr, let sb { append(sb, to: o) } else { o.error = st == noErr ? -1 : st }
        }, "encode")
    }
    check(VTCompressionSessionCompleteFrames(v, untilPresentationTimeStamp: .invalid), "finish")
    check(o.error, "encoder")
    if o.frames != count { fail("\(s.file): \(o.frames) of \(count) frames") }
    if (o.reordered > 0) != s.b { fail("\(s.file): the encoder made \(o.reordered) reordered frames, wanted \(s.b ? "some" : "none")") }
    do { try o.data.write(to: dir.appendingPathComponent(s.file)) } catch { fail("\(error.localizedDescription)") }
    print("\(s.file): \(s.w)x\(s.h), \(o.frames) frames, \(o.reordered) out of order, \(o.data.count / 1024) KiB")
}

guard CommandLine.arguments.count == 2 else { fail("usage: swift make-video-test-clips.swift <output folder, outside any git tree>") }
let dir = URL(fileURLWithPath: CommandLine.arguments[1]).standardizedFileURL.resolvingSymlinksInPath()
var up = dir
while up.path != "/" {
    if FileManager.default.fileExists(atPath: up.appendingPathComponent(".git").path) { fail("\(up.path) is a git tree: clips stay out of git") }
    up.deleteLastPathComponent()
}
do { try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true) } catch { fail("\(error.localizedDescription)") }
for s in specs { make(s, dir) }
print("Copy the three files to the root of the card, with an empty file named wcp-videoclips. PARKED CAR ONLY.")
