import Foundation
import ImageIO
import Vision

struct Fragment {
    let x: CGFloat
    let y: CGFloat
    let height: CGFloat
    let text: String
}

func fail(_ code: Int32, _ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

let data = (try? FileHandle.standardInput.readToEnd()) ?? Data()
guard let source = CGImageSourceCreateWithData(data as CFData, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
    fail(2, "cannot decode image")
}

// boxes come back for the upright image only when the EXIF rotation is passed along
let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
let rawOrientation = (properties?[kCGImagePropertyOrientation] as? NSNumber)?.uint32Value ?? 1
let orientation = CGImagePropertyOrientation(rawValue: rawOrientation) ?? .up

let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
// correction rewrites product names, item codes and the fiscal id
request.usesLanguageCorrection = false
request.recognitionLanguages = ["ru-RU", "en-US"]
// small print on a long receipt shot from a distance is below the default 1/32 cut-off
request.minimumTextHeight = 0

let barcodes = VNDetectBarcodesRequest()
barcodes.symbologies = [.qr]

let handler = VNImageRequestHandler(cgImage: image, orientation: orientation, options: [:])
do {
    try handler.perform([request, barcodes])
} catch {
    fail(4, "recognition failed: \(error)")
}

// Vision returns one fragment per column in arbitrary order: rebuild the printed lines
let observations = (request.results ?? []).sorted { $0.boundingBox.midY > $1.boundingBox.midY }
var rows: [[Fragment]] = []
var rowY: [CGFloat] = []
var rowH: [CGFloat] = []
for observation in observations {
    guard let candidate = observation.topCandidates(1).first else { continue }
    let box = observation.boundingBox
    let fragment = Fragment(x: box.minX, y: box.midY, height: box.height, text: candidate.string)
    if let last = rows.indices.last, abs(fragment.y - rowY[last]) < 0.5 * min(fragment.height, rowH[last]) {
        rows[last].append(fragment)
        rowY[last] = (rowY[last] + fragment.y) / 2
        rowH[last] = min(rowH[last], fragment.height)
    } else {
        rows.append([fragment])
        rowY.append(fragment.y)
        rowH.append(fragment.height)
    }
}
if rows.isEmpty {
    fail(3, "no text recognized")
}

for row in rows {
    print(row.sorted { $0.x < $1.x }.map(\.text).joined(separator: " "))
}
// skip multi-line payloads so a promo QR cannot inject arbitrary lines into stdout
for payload in (barcodes.results ?? []).compactMap(\.payloadStringValue)
where !payload.contains(where: \.isNewline) {
    print("QR \(payload)")
}
