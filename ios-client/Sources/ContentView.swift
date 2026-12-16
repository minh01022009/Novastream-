import SwiftUI
import UIKit

struct ContentView: View {
    @StateObject private var receiver = StreamReceiver()
    @AppStorage("novastream_usb_ip") private var usbHostIP = "172.20.10.2"
    @State private var fillScreen = false
    @State private var showOverlayHUD = false

    var body: some View {
        ZStack {
            if receiver.isConnected {
                Color.black.ignoresSafeArea()

                VideoDecoderView(receiver: receiver, fillScreen: fillScreen)
                    .ignoresSafeArea()

                TouchOverlay(
                    receiver: receiver,
                    fillScreen: fillScreen,
                    streamWidth: receiver.streamWidth,
                    streamHeight: receiver.streamHeight
                ) {
                    withAnimation(.easeInOut(duration: 0.18)) {
                        showOverlayHUD.toggle()
                    }
                }
                .ignoresSafeArea()

                if showOverlayHUD {
                    VStack {
                        HStack(spacing: 10) {
                            Text(receiver.streamResolution.isEmpty ? "USB Live" : receiver.streamResolution)
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundColor(.primary)

                            Spacer()

                            Button(fillScreen ? "Fit" : "Fill") {
                                fillScreen.toggle()
                            }
                            .buttonStyle(GlassPillButtonStyle())

                            Button("Sync") {
                                receiver.requestKeyframe()
                            }
                            .buttonStyle(GlassPillButtonStyle())

                            Button("Disconnect") {
                                receiver.disconnect()
                                showOverlayHUD = false
                            }
                            .buttonStyle(InkPrimaryPillStyle())
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .background(.ultraThinMaterial)
                        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 16, style: .continuous)
                                .stroke(Color.white.opacity(0.65), lineWidth: 1)
                        )
                        .padding(.horizontal, 18)
                        .padding(.top, 14)

                        Spacer()
                    }
                }
            } else {
                // Airy Frosted White Glass backdrop
                LinearGradient(
                    colors: [
                        Color(red: 0.94, green: 0.95, blue: 0.98),
                        Color(red: 0.89, green: 0.91, blue: 0.95)
                    ],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                .ignoresSafeArea()

                connectCard
            }
        }
        .preferredColorScheme(receiver.isConnected ? .dark : .light)
        .statusBar(hidden: receiver.isConnected)
        .onChange(of: receiver.isConnected) { connected in
            UIApplication.shared.isIdleTimerDisabled = connected
        }
    }

    private var connectCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("NOVASTREAM")
                        .font(.system(size: 11, weight: .semibold))
                        .tracking(1.4)
                        .foregroundColor(.secondary)
                    Spacer()
                    Text("USB ONLY")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundColor(.primary)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 4)
                        .background(Color.white.opacity(0.85))
                        .clipShape(Capsule())
                        .overlay(Capsule().stroke(Color.black.opacity(0.08), lineWidth: 0.8))
                }

                Text(receiver.statusText)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundColor(.primary)
            }
            .padding(14)
            .background(Color.white.opacity(0.72))
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(Color.white.opacity(0.95), lineWidth: 1)
            )

            VStack(alignment: .leading, spacing: 6) {
                Text("PC USB IP (from Novastream Host)")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundColor(.secondary)

                TextField("172.20.10.2", text: $usbHostIP)
                    .keyboardType(.decimalPad)
                    .textInputAutocapitalization(.never)
                    .disableAutocorrection(true)
                    .font(.system(size: 15, weight: .medium, design: .monospaced))
                    .foregroundColor(.primary)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 11)
                    .background(Color.white.opacity(0.78))
                    .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                            .stroke(Color.black.opacity(0.08), lineWidth: 0.8)
                    )
            }

            HStack(spacing: 10) {
                Button {
                    let cleanIP = usbHostIP.trimmingCharacters(in: .whitespacesAndNewlines)
                    receiver.connect(host: cleanIP, port: 9840)
                } label: {
                    Text("Connect")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundColor(.white)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 12)
                        .background(Color(red: 0.09, green: 0.09, blue: 0.11))
                        .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                }

                Button {
                    receiver.autoScanAndConnect(port: 9840) { ip in
                        usbHostIP = ip
                    }
                } label: {
                    Text(receiver.isScanning ? "Scanning..." : "Auto USB")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundColor(.primary)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 12)
                        .background(Color.white.opacity(0.85))
                        .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 11, style: .continuous)
                                .stroke(Color.black.opacity(0.10), lineWidth: 0.8)
                        )
                }
                .disabled(receiver.isScanning)
            }

            Text("Plug iPhone into Windows with Personal Hotspot (USB) enabled. Triple-tap while streaming for controls.")
                .font(.system(size: 11))
                .foregroundColor(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(16)
        .frame(maxWidth: 340)
        .background(.ultraThinMaterial)
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .stroke(Color.white.opacity(0.9), lineWidth: 1.2)
        )
        .shadow(color: Color.black.opacity(0.08), radius: 24, x: 0, y: 10)
        .padding(20)
    }
}

struct GlassPillButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .medium))
            .foregroundColor(.primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color.white.opacity(configuration.isPressed ? 0.55 : 0.78))
            .clipShape(Capsule())
    }
}

struct InkPrimaryPillStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .semibold))
            .foregroundColor(.white)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color(red: 0.09, green: 0.09, blue: 0.11).opacity(configuration.isPressed ? 0.75 : 1.0))
            .clipShape(Capsule())
    }
}
