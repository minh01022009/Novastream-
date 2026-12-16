import SwiftUI
import UIKit

struct ContentView: View {
    @StateObject private var receiver = StreamReceiver()
    @AppStorage("novastream_usb_ip") private var usbHostIP = "172.20.10.2"
    @State private var fillScreen = false
    @State private var showOverlayHUD = false
    @State private var showManualIP = false
    @State private var pulse = false

    var body: some View {
        ZStack {
            if receiver.isConnected {
                streamingView
            } else {
                landingView
            }
        }
        .preferredColorScheme(receiver.isConnected ? .dark : .light)
        .statusBar(hidden: receiver.isConnected)
        .onChange(of: receiver.isConnected) { connected in
            UIApplication.shared.isIdleTimerDisabled = connected
            if !connected {
                showOverlayHUD = false
            }
        }
    }

    // MARK: - Active Full-Screen Second Display
    private var streamingView: some View {
        ZStack {
            Color.black.ignoresSafeArea()

            VideoDecoderView(receiver: receiver, fillScreen: fillScreen)
                .ignoresSafeArea()

            TouchOverlay(
                receiver: receiver,
                fillScreen: fillScreen,
                streamWidth: receiver.streamWidth,
                streamHeight: receiver.streamHeight
            ) {
                withAnimation(.spring(response: 0.28, dampingFraction: 0.85)) {
                    showOverlayHUD.toggle()
                }
            }
            .ignoresSafeArea()

            if showOverlayHUD {
                VStack {
                    HStack(spacing: 8) {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(Color(red: 0.06, green: 0.73, blue: 0.51))
                                .frame(width: 7, height: 7)
                            Text(receiver.streamResolution.isEmpty ? "USB Live" : receiver.streamResolution)
                                .font(.system(size: 12, weight: .semibold, design: .rounded))
                                .foregroundColor(.primary)
                        }
                        .padding(.leading, 4)

                        Spacer(minLength: 10)

                        Button {
                            fillScreen.toggle()
                        } label: {
                            Label(fillScreen ? "Fit" : "Fill", systemImage: fillScreen ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                        }
                        .buttonStyle(HudGlassPillStyle())

                        Button {
                            receiver.requestKeyframe()
                        } label: {
                            Image(systemName: "arrow.triangle.2.circlepath")
                        }
                        .buttonStyle(HudGlassPillStyle())

                        Button {
                            receiver.disconnect()
                        } label: {
                            Image(systemName: "xmark")
                        }
                        .buttonStyle(HudInkPillStyle())
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial)
                    .clipShape(Capsule())
                    .overlay(Capsule().stroke(Color.white.opacity(0.6), lineWidth: 0.9))
                    .shadow(color: .black.opacity(0.22), radius: 16, y: 6)
                    .frame(maxWidth: 420)
                    .padding(.top, 14)
                    .padding(.horizontal, 16)

                    Spacer()
                }
                .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
    }

    // MARK: - Minimalist Apple Frosted White Glass Landing
    private var landingView: some View {
        ZStack {
            // Luminous pearl-white ambient canvas
            Color(red: 0.96, green: 0.965, blue: 0.985).ignoresSafeArea()

            GeometryReader { geo in
                ZStack {
                    Circle()
                        .fill(Color(red: 0.80, green: 0.88, blue: 1.0).opacity(0.42))
                        .frame(width: geo.size.width * 0.85)
                        .blur(radius: 75)
                        .offset(x: -geo.size.width * 0.25, y: -geo.size.height * 0.26)

                    Circle()
                        .fill(Color.white.opacity(0.95))
                        .frame(width: geo.size.width * 0.75)
                        .blur(radius: 60)
                        .offset(x: geo.size.width * 0.28, y: geo.size.height * 0.22)

                    Circle()
                        .fill(Color(red: 0.86, green: 0.89, blue: 0.96).opacity(0.45))
                        .frame(width: geo.size.width * 0.6)
                        .blur(radius: 65)
                        .offset(x: geo.size.width * 0.18, y: -geo.size.height * 0.18)
                }
            }
            .ignoresSafeArea()

            ScrollView(showsIndicators: false) {
                VStack(spacing: 26) {
                    Spacer(minLength: 24)

                    // Top subtle status badge
                    HStack(spacing: 7) {
                        Circle()
                            .fill(receiver.isScanning ? Color.black : Color(red: 0.06, green: 0.73, blue: 0.51))
                            .frame(width: 7, height: 7)
                            .scaleEffect(pulse ? 1.25 : 0.9)
                            .opacity(pulse ? 0.95 : 0.65)
                        Text(receiver.statusText)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundColor(Color.black.opacity(0.68))
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .background(.ultraThinMaterial)
                    .clipShape(Capsule())
                    .overlay(Capsule().stroke(Color.white.opacity(0.95), lineWidth: 1))
                    .shadow(color: Color.black.opacity(0.04), radius: 10, y: 4)

                    // Center Device Link Illustration
                    VStack(spacing: 16) {
                        ZStack {
                            Circle()
                                .fill(Color.white.opacity(0.65))
                                .frame(width: 112, height: 112)
                                .overlay(Circle().stroke(Color.white, lineWidth: 1.5))
                                .shadow(color: Color.black.opacity(0.06), radius: 22, y: 10)

                            HStack(spacing: 10) {
                                Image(systemName: "laptopcomputer")
                                    .font(.system(size: 26, weight: .light))
                                    .foregroundColor(Color(red: 0.10, green: 0.11, blue: 0.13))

                                Image(systemName: "arrow.right")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundColor(Color.black.opacity(0.32))

                                Image(systemName: "iphone")
                                    .font(.system(size: 24, weight: .light))
                                    .foregroundColor(Color(red: 0.10, green: 0.11, blue: 0.13))
                            }
                        }

                        VStack(spacing: 5) {
                            Text("Novastream")
                                .font(.system(size: 28, weight: .semibold, design: .rounded))
                                .foregroundColor(Color(red: 0.08, green: 0.09, blue: 0.11))

                            Text("Ultra-low-latency USB display")
                                .font(.system(size: 14, weight: .regular))
                                .foregroundColor(Color.black.opacity(0.48))
                        }
                    }

                    // Frosted Glass Action Dock
                    VStack(spacing: 12) {
                        Button {
                            receiver.autoScanAndConnect(preferredIP: usbHostIP, port: 9840) { ip in
                                usbHostIP = ip
                            }
                        } label: {
                            HStack(spacing: 8) {
                                if receiver.isScanning {
                                    ProgressView()
                                        .progressViewStyle(CircularProgressViewStyle(tint: .white))
                                        .scaleEffect(0.85)
                                } else {
                                    Image(systemName: "cable.connector.horizontal")
                                        .font(.system(size: 14, weight: .semibold))
                                }
                                Text(receiver.isScanning ? "Connecting USB..." : "Connect USB Display")
                                    .font(.system(size: 15, weight: .semibold))
                            }
                            .foregroundColor(.white)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 15)
                            .background(Color(red: 0.08, green: 0.09, blue: 0.11))
                            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                            .shadow(color: Color.black.opacity(0.14), radius: 12, y: 6)
                        }
                        .disabled(receiver.isScanning)

                        // Minimal expandable manual IP row
                        Button {
                            withAnimation(.spring(response: 0.3, dampingFraction: 0.85)) {
                                showManualIP.toggle()
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Text(usbHostIP)
                                    .font(.system(size: 12, weight: .medium, design: .monospaced))
                                Text("·")
                                Text(showManualIP ? "Hide IP" : "Manual IP")
                                    .font(.system(size: 12, weight: .medium))
                            }
                            .foregroundColor(Color.black.opacity(0.46))
                            .padding(.top, 2)
                        }

                        if showManualIP {
                            HStack(spacing: 8) {
                                TextField("172.20.10.2", text: $usbHostIP)
                                    .keyboardType(.decimalPad)
                                    .textInputAutocapitalization(.never)
                                    .disableAutocorrection(true)
                                    .font(.system(size: 14, weight: .medium, design: .monospaced))
                                    .foregroundColor(.primary)
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 10)
                                    .background(Color.white.opacity(0.85))
                                    .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                                            .stroke(Color.black.opacity(0.08), lineWidth: 0.8)
                                    )

                                Button("Go") {
                                    let clean = usbHostIP.trimmingCharacters(in: .whitespacesAndNewlines)
                                    receiver.connect(host: clean, port: 9840)
                                }
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundColor(.primary)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 10)
                                .background(Color.white.opacity(0.92))
                                .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                                        .stroke(Color.black.opacity(0.08), lineWidth: 0.8)
                                )
                            }
                            .transition(.opacity.combined(with: .move(edge: .top)))
                        }
                    }
                    .padding(16)
                    .background(.ultraThinMaterial)
                    .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 24, style: .continuous)
                            .stroke(Color.white.opacity(0.95), lineWidth: 1.2)
                    )
                    .shadow(color: Color.black.opacity(0.06), radius: 24, y: 12)
                    .frame(maxWidth: 340)

                    // Subtle bottom hint
                    Text("Triple-tap anywhere while streaming for controls")
                        .font(.system(size: 11.5))
                        .foregroundColor(Color.black.opacity(0.36))

                    Spacer(minLength: 20)
                }
                .padding(.horizontal, 24)
                .frame(maxWidth: .infinity)
            }
        }
        .onAppear {
            withAnimation(.easeInOut(duration: 1.6).repeatForever(autoreverses: true)) {
                pulse = true
            }
        }
    }
}

struct HudGlassPillStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .medium))
            .foregroundColor(.primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color.white.opacity(configuration.isPressed ? 0.5 : 0.82))
            .clipShape(Capsule())
    }
}

struct HudInkPillStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .semibold))
            .foregroundColor(.white)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color(red: 0.09, green: 0.09, blue: 0.11).opacity(configuration.isPressed ? 0.72 : 1.0))
            .clipShape(Capsule())
    }
}
