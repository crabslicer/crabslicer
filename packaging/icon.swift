// SPDX-License-Identifier: AGPL-3.0-only

// Draws an SVG file as a square PNG, on macOS. After a change to docs/icon.svg:
//
//     swift packaging/icon.swift docs/icon.svg crates/app/src/icon.png 256
//     swift packaging/icon.swift docs/icon.svg packaging/icon.png 1024

import AppKit

let arguments = CommandLine.arguments

guard arguments.count == 4, let size = Int(arguments[3]), let picture = NSImage(contentsOfFile: arguments[1]) else {
    fatalError("which SVG, to which PNG, and how many pixels wide?")
}

let pixels = NSBitmapImageRep(
    bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
    isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!

NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: pixels)
picture.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
NSGraphicsContext.current?.flushGraphics()

try pixels.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: arguments[2]))
