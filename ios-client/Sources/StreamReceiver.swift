import Foundation
import Network

enum InputActionCode: UInt8 {
    case move = 0x01
    case leftDown = 0x02
    case leftUp = 0x03
    case rightClick = 0x04
    case scroll = 0x05
}

final class StreamReceiver: ObservableObject {
    @Published var isConnected = false
    @Published var isScanning = false
    @Published var statusText = "Ready for USB"
    @Published var streamResolution = ""
    @Published var streamWidth: CGFloat = 1920
    @Published var streamHeight: CGFloat = 1080

    var onVideoFrame: ((Data, Bool) -> Void)?
    var onResetDecoder: (() -> Void)?

    private var connection: NWConnection?
    private let audioPlayer = AudioPlayer()
    private let queue = DispatchQueue(label: "com.novastream.usb.net", qos: .userInteractive)
    private var receiveBuffer = Data()
    private var readOffset = 0

    private let headerSize = 16
    private let magic0: UInt8 = 0x4E // 'N'
    private let magic1: UInt8 = 0x53 // 'S'

    private func makeLowLatencyParams(timeoutSec: Int? = nil) -> NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.enableKeepalive = true
        tcp.keepaliveIdle = 5
        if let timeoutSec {
            tcp.connectionTimeout = timeoutSec
        }
        return NWParameters(tls: nil, tcp: tcp)
    }

    /// Auto-discover PC Host across iPhone USB Tethering subnet (172.20.10.2 .. 172.20.10.6)
    /// Reuses the winning socket directly so there is zero reconnect flicker.
    func autoScanAndConnect(preferredIP: String? = nil, port: UInt16 = 9840, onFoundIP: @escaping (String) -> Void) {
        guard !isConnected else { return }
        DispatchQueue.main.async {
            self.isScanning = true
            self.statusText = "Finding PC over USB..."
        }

        var candidates: [String] = []
        if let pref = preferredIP?.trimmingCharacters(in: .whitespacesAndNewlines), !pref.isEmpty {
            candidates.append(pref)
        }
        for lastOctet in 2...6 {
            let ip = "172.20.10.\(lastOctet)"
            if !candidates.contains(ip) {
                candidates.append(ip)
            }
        }

        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            DispatchQueue.main.async { self.isScanning = false }
            return
        }

        let lock = NSLock()
        var found = false
        var remaining = candidates.count
        var probes: [NWConnection] = []

        let finishFailure = {
            for c in probes { c.cancel() }
            DispatchQueue.main.async {
                self.isScanning = false
                self.statusText = "PC Host not running (start Novastream on PC)"
            }
        }

        // Hard 3.5s scan timeout so UI can NEVER hang on "Connecting USB..."
        queue.asyncAfter(deadline: .now() + 3.5) { [weak self] in
            guard let self else { return }
            lock.lock()
            let stillSearching = !found
            if stillSearching { found = true }
            lock.unlock()
            if stillSearching {
                finishFailure()
            }
        }

        for ip in candidates {
            let probe = NWConnection(
                host: NWEndpoint.Host(ip),
                port: nwPort,
                using: makeLowLatencyParams(timeoutSec: 2)
            )
            probes.append(probe)

            probe.stateUpdateHandler = { [weak self] state in
                guard let self else { return }
                switch state {
                case .ready:
                    lock.lock()
                    let won = !found
                    if won { found = true }
                    lock.unlock()

                    if won {
                        for other in probes where other !== probe {
                            other.cancel()
                        }
                        DispatchQueue.main.async {
                            self.isScanning = false
                            onFoundIP(ip)
                        }
                        self.adoptReadyConnection(probe, hostLabel: ip)
                    } else {
                        probe.cancel()
                    }
                case .waiting, .failed, .cancelled:
                    probe.cancel()
                    lock.lock()
                    remaining -= 1
                    let allDone = remaining <= 0 && !found
                    if allDone { found = true }
                    lock.unlock()
                    if allDone {
                        finishFailure()
                    }
                default:
                    break
                }
            }
            probe.start(queue: queue)
        }
    }

    func connect(host: String, port: UInt16 = 9840) {
        disconnect()
        onResetDecoder?()

        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            DispatchQueue.main.async { self.statusText = "Invalid port" }
            return
        }

        let conn = NWConnection(
            host: NWEndpoint.Host(host),
            port: nwPort,
            using: makeLowLatencyParams(timeoutSec: 4)
        )
        self.connection = conn
        resetBuffer()

        DispatchQueue.main.async {
            self.statusText = "Connecting \(host)..."
        }

        attachActiveHandlers(conn, hostLabel: host)
        conn.start(queue: queue)
    }

    private func adoptReadyConnection(_ conn: NWConnection, hostLabel: String) {
        connection?.cancel()
        connection = conn
        onResetDecoder?()
        resetBuffer()

        attachActiveHandlers(conn, hostLabel: hostLabel)
        DispatchQueue.main.async {
            self.isConnected = true
            self.statusText = "Connected · \(hostLabel)"
        }
        requestKeyframe()
        readLoop(for: conn)
    }

    private func attachActiveHandlers(_ conn: NWConnection, hostLabel: String) {
        conn.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            guard self.connection === conn else { return }
            switch state {
            case .ready:
                DispatchQueue.main.async {
                    self.isConnected = true
                    self.statusText = "Connected · \(hostLabel)"
                }
                self.requestKeyframe()
                self.readLoop(for: conn)
            case .waiting(let err):
                DispatchQueue.main.async {
                    self.isConnected = false
                    self.statusText = "Cannot reach PC (\(err.localizedDescription))"
                }
                self.disconnect()
            case .failed:
                DispatchQueue.main.async {
                    self.isConnected = false
                    self.statusText = "USB link lost"
                }
                self.disconnect()
            case .cancelled:
                DispatchQueue.main.async {
                    self.isConnected = false
                    if self.statusText.hasPrefix("Connected") {
                        self.statusText = "Ready for USB"
                    }
                }
            default:
                break
            }
        }
    }

    func disconnect() {
        let old = connection
        connection = nil
        old?.cancel()
        audioPlayer.stop()
        resetBuffer()
        DispatchQueue.main.async {
            self.isConnected = false
            self.isScanning = false
        }
    }

    private func resetBuffer() {
        receiveBuffer.removeAll(keepingCapacity: true)
        readOffset = 0
    }

    func requestKeyframe() {
        sendPacket(type: 0x11, flags: 0, timestamp: 0, payload: Data())
    }

    func sendTouch(action: InputActionCode, x: Float, y: Float, dx: Float = 0, dy: Float = 0) {
        var payload = Data(capacity: 17)
        payload.append(action.rawValue)
        appendFloatBE(&payload, x)
        appendFloatBE(&payload, y)
        appendFloatBE(&payload, dx)
        appendFloatBE(&payload, dy)
        sendPacket(type: 0x10, flags: 0, timestamp: 0, payload: payload)
    }

    private func sendPacket(type: UInt8, flags: UInt8, timestamp: UInt64, payload: Data) {
        guard let conn = connection else { return }
        var packet = Data(capacity: headerSize + payload.count)
        packet.append(magic0)
        packet.append(magic1)
        packet.append(type)
        packet.append(flags)
        var lenBE = UInt32(payload.count).bigEndian
        packet.append(Data(bytes: &lenBE, count: 4))
        var tsBE = timestamp.bigEndian
        packet.append(Data(bytes: &tsBE, count: 8))
        packet.append(payload)

        conn.send(content: packet, completion: .contentProcessed { _ in })
    }

    private func readLoop(for conn: NWConnection) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 512 * 1024) { [weak self] data, _, isComplete, error in
            guard let self, self.connection === conn else { return }
            if let data, !data.isEmpty {
                self.receiveBuffer.append(data)
                self.drainPackets()
            }
            if isComplete || error != nil {
                self.disconnect()
                return
            }
            self.readLoop(for: conn)
        }
    }

    private func drainPackets() {
        while receiveBuffer.count - readOffset >= headerSize {
            let base = receiveBuffer.startIndex + readOffset
            if receiveBuffer[base] != magic0 || receiveBuffer[base + 1] != magic1 {
                readOffset += 1
                continue
            }

            let pktType = receiveBuffer[base + 2]
            let flags = receiveBuffer[base + 3]

            let payloadLen = Int(
                UInt32(receiveBuffer[base + 4]) << 24 |
                UInt32(receiveBuffer[base + 5]) << 16 |
                UInt32(receiveBuffer[base + 6]) << 8 |
                UInt32(receiveBuffer[base + 7])
            )

            let totalNeeded = headerSize + payloadLen
            if receiveBuffer.count - readOffset < totalNeeded {
                break
            }

            var ts: UInt64 = 0
            for i in 0..<8 {
                ts = (ts << 8) | UInt64(receiveBuffer[base + 8 + i])
            }

            let payloadStart = base + headerSize
            let payload = receiveBuffer.subdata(in: payloadStart..<(payloadStart + payloadLen))
            readOffset += totalNeeded

            handlePacket(type: pktType, flags: flags, timestamp: ts, payload: payload)
        }

        // Compact consumed prefix periodically without excessive reallocation
        if readOffset > 0 && (readOffset == receiveBuffer.count || readOffset > 256 * 1024) {
            receiveBuffer.removeFirst(readOffset)
            readOffset = 0
        }
    }

    private func handlePacket(type: UInt8, flags: UInt8, timestamp: UInt64, payload: Data) {
        switch type {
        case 0x01: // VideoFrame (H.264 Annex-B)
            let isKeyframe = (flags & 0x01) != 0
            onVideoFrame?(payload, isKeyframe)
        case 0x02: // StreamConfig (also fires on hot-swap between Display 1 and Extend Display 2)
            if payload.count >= 6 {
                let w = (UInt16(payload[0]) << 8) | UInt16(payload[1])
                let h = (UInt16(payload[2]) << 8) | UInt16(payload[3])
                let fps = (UInt16(payload[4]) << 8) | UInt16(payload[5])
                onResetDecoder?()
                DispatchQueue.main.async {
                    self.streamWidth = CGFloat(max(w, 1))
                    self.streamHeight = CGFloat(max(h, 1))
                    self.streamResolution = "\(w)×\(h) · \(fps)Hz"
                }
            }
        case 0x03: // Ping -> immediately Pong back
            sendPacket(type: 0x04, flags: 0, timestamp: timestamp, payload: Data())
        case 0x05: // AudioFrame (PCM Int16 LE)
            audioPlayer.enqueuePCM16(payload)
        case 0x06: // AudioConfig (sample_rate u32 BE, channels u8, bits u8)
            if payload.count >= 6 {
                let sr = UInt32(payload[0]) << 24 |
                    UInt32(payload[1]) << 16 |
                    UInt32(payload[2]) << 8 |
                    UInt32(payload[3])
                let ch = UInt32(payload[4])
                audioPlayer.configure(sampleRate: Double(sr), channels: ch)
            }
        default:
            break
        }
    }

    private func appendFloatBE(_ data: inout Data, _ value: Float) {
        var bits = value.bitPattern.bigEndian
        data.append(Data(bytes: &bits, count: 4))
    }
}
