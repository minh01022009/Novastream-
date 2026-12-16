import AVFoundation
import CoreMedia
import SwiftUI
import UIKit

/// Hardware-accelerated H.264 Annex-B -> AVSampleBufferDisplayLayer renderer (VideoToolbox).
final class VideoDisplayUIView: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }

    var displayLayer: AVSampleBufferDisplayLayer {
        layer as! AVSampleBufferDisplayLayer
    }

    private var sps: Data?
    private var pps: Data?
    private var formatDesc: CMVideoFormatDescription?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        displayLayer.videoGravity = .resizeAspect
        displayLayer.backgroundColor = UIColor.black.cgColor
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func setFillMode(_ fill: Bool) {
        displayLayer.videoGravity = fill ? .resizeAspectFill : .resizeAspect
    }

    func reset() {
        sps = nil
        pps = nil
        formatDesc = nil
        DispatchQueue.main.async { [weak self] in
            self?.displayLayer.flushAndRemoveImage()
        }
    }

    func enqueueAnnexBFrame(_ annexB: Data) {
        let nalus = splitAnnexBNALUs(annexB)
        var vclNalus: [Data] = []
        var paramsChanged = false

        for nalu in nalus {
            guard let first = nalu.first else { continue }
            let nalType = first & 0x1F
            if nalType == 7 {
                if sps != nalu {
                    sps = nalu
                    paramsChanged = true
                }
            } else if nalType == 8 {
                if pps != nalu {
                    pps = nalu
                    paramsChanged = true
                }
            } else if nalType == 1 || nalType == 5 {
                vclNalus.append(nalu)
            }
        }

        if paramsChanged, let spsData = sps, let ppsData = pps {
            rebuildFormatDescription(sps: spsData, pps: ppsData)
        }

        guard let fmt = formatDesc, !vclNalus.isEmpty else { return }

        // Pack VCL NALUs into AVCC (4-byte big-endian length prefix)
        var avcc = Data()
        for nalu in vclNalus {
            var lengthBE = UInt32(nalu.count).bigEndian
            avcc.append(Data(bytes: &lengthBE, count: 4))
            avcc.append(nalu)
        }

        var blockBuffer: CMBlockBuffer?
        let statusAlloc = avcc.withUnsafeBytes { rawBuf -> OSStatus in
            guard let basePtr = rawBuf.baseAddress else { return -1 }
            var bb: CMBlockBuffer?
            let s1 = CMBlockBufferCreateWithMemoryBlock(
                allocator: kCFAllocatorDefault,
                memoryBlock: nil,
                blockLength: avcc.count,
                blockAllocator: kCFAllocatorDefault,
                customBlockSource: nil,
                offsetToData: 0,
                dataLength: avcc.count,
                flags: 0,
                blockBufferOut: &bb
            )
            guard s1 == kCMBlockBufferNoErr, let bb else { return s1 }
            let s2 = CMBlockBufferReplaceDataBytes(
                with: basePtr,
                blockBuffer: bb,
                offsetIntoDestination: 0,
                dataLength: avcc.count
            )
            blockBuffer = bb
            return s2
        }

        guard statusAlloc == kCMBlockBufferNoErr, let blockBuffer else { return }

        var sampleBuffer: CMSampleBuffer?
        var sampleSize = avcc.count
        let statusSample = CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault,
            dataBuffer: blockBuffer,
            formatDescription: fmt,
            sampleCount: 1,
            sampleTimingEntryCount: 0,
            sampleTimingArray: nil,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &sampleSize,
            sampleBufferOut: &sampleBuffer
        )

        guard statusSample == noErr, let sampleBuffer else { return }

        // Ultra-low-latency: display immediately without buffering queue
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: true) {
            let dict = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dict,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque()
            )
        }

        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            if self.displayLayer.status == .failed {
                self.displayLayer.flush()
            }
            self.displayLayer.enqueue(sampleBuffer)
        }
    }

    private func rebuildFormatDescription(sps: Data, pps: Data) {
        sps.withUnsafeBytes { spsRaw in
            pps.withUnsafeBytes { ppsRaw in
                guard let spsPtr = spsRaw.bindMemory(to: UInt8.self).baseAddress,
                      let ppsPtr = ppsRaw.bindMemory(to: UInt8.self).baseAddress else { return }
                let pointers: [UnsafePointer<UInt8>] = [spsPtr, ppsPtr]
                let sizes: [Int] = [sps.count, pps.count]
                var desc: CMVideoFormatDescription?
                let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault,
                    parameterSetCount: 2,
                    parameterSetPointers: pointers,
                    parameterSetSizes: sizes,
                    nalUnitHeaderLength: 4,
                    formatDescriptionOut: &desc
                )
                if status == noErr {
                    self.formatDesc = desc
                }
            }
        }
    }

    private func splitAnnexBNALUs(_ data: Data) -> [Data] {
        var result: [Data] = []
        let bytes = [UInt8](data)
        let count = bytes.count
        var i = 0
        var naluStart = -1

        while i < count {
            var scLen = 0
            if i + 3 < count && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 0 && bytes[i + 3] == 1 {
                scLen = 4
            } else if i + 2 < count && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 1 {
                scLen = 3
            }

            if scLen > 0 {
                if naluStart >= 0 && i > naluStart {
                    result.append(Data(bytes[naluStart..<i]))
                }
                i += scLen
                naluStart = i
            } else {
                i += 1
            }
        }

        if naluStart >= 0 && naluStart < count {
            result.append(Data(bytes[naluStart..<count]))
        }
        return result
    }
}

struct VideoDecoderView: UIViewRepresentable {
    let receiver: StreamReceiver
    let fillScreen: Bool

    func makeUIView(context: Context) -> VideoDisplayUIView {
        let view = VideoDisplayUIView()
        receiver.onVideoFrame = { [weak view] data, _ in
            view?.enqueueAnnexBFrame(data)
        }
        receiver.onResetDecoder = { [weak view] in
            view?.reset()
        }
        return view
    }

    func updateUIView(_ uiView: VideoDisplayUIView, context: Context) {
        uiView.setFillMode(fillScreen)
    }
}
