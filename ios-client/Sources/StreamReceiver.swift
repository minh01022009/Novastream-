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
    private let queue = DispatchQueue(label: "com.novastream.usb.net", qos: .userInteractive)
    private var receiveBuffer = Data()

    private let headerSize = 16
    private let magic0: UInt8 = 0x4E // 'N'
    private let magic1: UInt8 = 0x53 // 'S'

    /// Auto-discover PC Host across iPhone USB Tethering subnet (172.20.10.2 .. 172.20.10.6)
    func autoScanAndConnect(port: UInt16 = 9840, onFoundIP: @escaping (String) -> Void) {
        guard !isConnected else { return }
        DispatchQueue.main.async {
            self.isScanning = true
            self.statusText = "Scanning USB cable..."
        }

        let candidates = (2...6).map { "172.20.10.\($0)" }
        let lock = NSLock()
        var found = false
        var remaining = candidates.count
        var probeConns: [NWConnection] = []

        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            DispatchQueue.main.async { self.isScanning = false }
            return
        }

        for ip in candidates {
            let tcp = NWProtocolTCP.Options()
            tcp.connectionTimeout = 2
            let probe = NWConnection(host: NWEndpoint.Host(ip), port: nwPort, using: NWParameters(tls: nil, tcp: tcp))
            probeConns.append(probe)

            probe.stateUpdateHandler = { [weak self] state in
                guard let self else { return }
                switch state {
                case .ready:
                    lock.lock()
                    let shouldConnect = !found
                    if shouldConnect { found = true }
                    lock.unlock()

                    probe.cancel()
                    if shouldConnect {
                        for c in probeConns { c.cancel() }
                        DispatchQueue.main.async {
                            self.isScanning = false
                            onFoundIP(ip)
                            self.connect(host: ip, port: port)
                        }
                    }
                case .failed, .cancelled:
                    lock.lock()
                    remaining -= 1
                    let allDone = remaining <= 0 && !found
                    lock.unlock()
                    if allDone {
                        DispatchQueue.main.async {
                            self.isScanning = false
                            self.statusText = "No PC found on USB"
                        }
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

        let tcpOptions = NWProtocolTCP.Options()
        tcpOptions.noDelay = true
        tcpOptions.enableFastOpen = true
        let params = NWParameters(tls: nil, tcp: tcpOptions)

        guard let nwPort = NWEndpoint.Port(rawValue: port) else {
            DispatchQueue.main.async { self.statusText = "Invalid port" }
            return
        }

        let conn = NWConnection(host: NWEndpoint.Host(host), port: nwPort, using: params)
        self.connection = conn
        self.receiveBuffer.removeAll(keepingCapacity: true)

        DispatchQueue.main.async {
            self.statusText = "Connecting \(host):\(port)..."
        }

        conn.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                DispatchQueue.main.async {
                    self.isConnected = true
                    self.statusText = "USB Connected"
                }
                self.requestKeyframe()
                self.readLoop()
            case .failed(let err):
                DispatchQueue.main.async {
                    self.isConnected = false
                    self.statusText = "Error: \(err.localizedDescription)"
                }
                self.disconnect()
            case .cancelled:
                DispatchQueue.main.async {
                    self.isConnected = false
                    self.statusText = "Disconnected"
                }
            default:
                break
            }
        }

        conn.start(queue: queue)
    }

    func disconnect() {
        connection?.cancel()
        connection = nil
        receiveBuffer.removeAll(keepingCapacity: false)
        DispatchQueue.main.async {
            self.isConnected = false
        }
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

    private func readLoop() {
        connection?.receive(minimumIncompleteLength: 1, maximumLength: 256 * 1024) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty {
                self.receiveBuffer.append(data)
                self.drainPackets()
            }
            if isComplete || error != nil {
                self.disconnect()
                return
            }
            self.readLoop()
        }
    }

    private func drainPackets() {
        while receiveBuffer.count >= headerSize {
            let b0 = receiveBuffer[receiveBuffer.startIndex]
            let b1 = receiveBuffer[receiveBuffer.startIndex + 1]
            if b0 != magic0 || b1 != magic1 {
                receiveBuffer.removeFirst()
                continue
            }

            let pktType = receiveBuffer[receiveBuffer.startIndex + 2]
            let flags = receiveBuffer[receiveBuffer.startIndex + 3]

            let lenStart = receiveBuffer.startIndex + 4
            let payloadLen = Int(
                UInt32(receiveBuffer[lenStart]) << 24 |
                UInt32(receiveBuffer[lenStart + 1]) << 16 |
                UInt32(receiveBuffer[lenStart + 2]) << 8 |
                UInt32(receiveBuffer[lenStart + 3])
            )

            let totalNeeded = headerSize + payloadLen
            if receiveBuffer.count < totalNeeded {
                break
            }

            let tsStart = receiveBuffer.startIndex + 8
            var ts: UInt64 = 0
            for i in 0..<8 {
                ts = (ts << 8) | UInt64(receiveBuffer[tsStart + i])
            }

            let payloadStart = receiveBuffer.startIndex + headerSize
            let payload = receiveBuffer.subdata(in: payloadStart..<(payloadStart + payloadLen))
            receiveBuffer.removeSubrange(receiveBuffer.startIndex..<(receiveBuffer.startIndex + totalNeeded))

            handlePacket(type: pktType, flags: flags, timestamp: ts, payload: payload)
        }
    }

    private func handlePacket(type: UInt8, flags: UInt8, timestamp: UInt64, payload: Data) {
        switch type {
        case 0x01: // VideoFrame (H.264 Annex-B)
            let isKeyframe = (flags & 0x01) != 0
            onVideoFrame?(payload, isKeyframe)
        case 0x02: // StreamConfig
            if payload.count >= 6 {
                let w = (UInt16(payload[0]) << 8) | UInt16(payload[1])
                let h = (UInt16(payload[2]) << 8) | UInt16(payload[3])
                let fps = (UInt16(payload[4]) << 8) | UInt16(payload[5])
                DispatchQueue.main.async {
                    self.streamWidth = CGFloat(max(w, 1))
                    self.streamHeight = CGFloat(max(h, 1))
                    self.streamResolution = "\(w)×\(h) · \(fps)Hz"
                }
            }
        case 0x03: // Ping -> immediately Pong back for USB RTT measurement
            sendPacket(type: 0x04, flags: 0, timestamp: timestamp, payload: Data())
        default:
            break
        }
    }

    private func appendFloatBE(_ data: inout Data, _ value: Float) {
        var bits = value.bitPattern.bigEndian
        data.append(Data(bytes: &bits, count: 4))
    }
}
