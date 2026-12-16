import AVFoundation
import Foundation

/// Ultra-low-latency PCM Int16 LE audio player backed by AVAudioEngine (~10-20ms).
final class AudioPlayer {
    private let engine = AVAudioEngine()
    private let playerNode = AVAudioPlayerNode()
    private var audioFormat: AVAudioFormat?
    private let queue = DispatchQueue(label: "com.novastream.audio", qos: .userInteractive)
    private var queuedBuffers = 0
    private let maxQueuedBuffers = 5
    private var isStarted = false

    func configure(sampleRate: Double, channels: UInt32) {
        queue.async { [weak self] in
            self?.setupEngine(sampleRate: sampleRate, channels: channels)
        }
    }

    private func setupEngine(sampleRate: Double, channels: UInt32) {
        stopInternal()

        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .default, options: [.mixWithOthers])
            try session.setPreferredSampleRate(sampleRate)
            try session.setPreferredIOBufferDuration(0.01)
            try session.setActive(true)
        } catch {
            return
        }

        guard let fmt = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: sampleRate,
            channels: AVAudioChannelCount(max(channels, 1)),
            interleaved: false
        ) else {
            return
        }

        audioFormat = fmt
        engine.attach(playerNode)
        engine.connect(playerNode, to: engine.mainMixerNode, format: fmt)

        do {
            try engine.start()
            playerNode.play()
            isStarted = true
        } catch {
            isStarted = false
        }
    }

    func enqueuePCM16(_ data: Data) {
        queue.async { [weak self] in
            guard let self, self.isStarted, let fmt = self.audioFormat else { return }

            // Drop excess buffers if playback falls behind to guarantee constant ultra-low latency
            if self.queuedBuffers >= self.maxQueuedBuffers {
                return
            }

            let channels = Int(fmt.channelCount)
            let bytesPerFrame = channels * 2
            guard bytesPerFrame > 0 else { return }
            let frameCount = data.count / bytesPerFrame
            guard frameCount > 0 else { return }

            guard let buffer = AVAudioPCMBuffer(
                pcmFormat: fmt,
                frameCapacity: AVAudioFrameCount(frameCount)
            ) else { return }
            buffer.frameLength = AVAudioFrameCount(frameCount)

            guard let floatData = buffer.floatChannelData else { return }
            let scale: Float = 1.0 / 32768.0

            data.withUnsafeBytes { raw in
                let i16Ptr = raw.bindMemory(to: Int16.self)
                if channels == 2 {
                    let left = floatData[0]
                    let right = floatData[1]
                    for i in 0..<frameCount {
                        left[i] = Float(Int16(littleEndian: i16Ptr[i * 2])) * scale
                        right[i] = Float(Int16(littleEndian: i16Ptr[i * 2 + 1])) * scale
                    }
                } else {
                    for c in 0..<channels {
                        let dst = floatData[c]
                        for i in 0..<frameCount {
                            dst[i] = Float(Int16(littleEndian: i16Ptr[i * channels + c])) * scale
                        }
                    }
                }
            }

            self.queuedBuffers += 1
            self.playerNode.scheduleBuffer(buffer) { [weak self] in
                self?.queue.async {
                    guard let self else { return }
                    self.queuedBuffers = max(0, self.queuedBuffers - 1)
                }
            }
        }
    }

    func stop() {
        queue.async { [weak self] in
            self?.stopInternal()
        }
    }

    private func stopInternal() {
        if isStarted {
            playerNode.stop()
            engine.stop()
            engine.reset()
            isStarted = false
        }
        queuedBuffers = 0
        audioFormat = nil
    }
}
