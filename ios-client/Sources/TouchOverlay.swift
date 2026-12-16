import SwiftUI
import UIKit

/// Transparent multi-touch surface mapping iPhone gestures to Windows mouse/scroll events.
struct TouchOverlay: UIViewRepresentable {
    let receiver: StreamReceiver
    let fillScreen: Bool
    let streamWidth: CGFloat
    let streamHeight: CGFloat
    let onThreeFingerTap: () -> Void

    func makeUIView(context: Context) -> TouchSurfaceView {
        let view = TouchSurfaceView()
        view.receiver = receiver
        view.fillScreen = fillScreen
        view.streamAspect = streamWidth / max(streamHeight, 1)
        view.onThreeFingerTap = onThreeFingerTap
        return view
    }

    func updateUIView(_ uiView: TouchSurfaceView, context: Context) {
        uiView.receiver = receiver
        uiView.fillScreen = fillScreen
        uiView.streamAspect = streamWidth / max(streamHeight, 1)
        uiView.onThreeFingerTap = onThreeFingerTap
    }
}

final class TouchSurfaceView: UIView {
    weak var receiver: StreamReceiver?
    var fillScreen: Bool = false
    var streamAspect: CGFloat = 16.0 / 9.0
    var onThreeFingerTap: (() -> Void)?

    private var lastScrollPoint: CGPoint?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .clear
        isMultipleTouchEnabled = true

        let longPress = UILongPressGestureRecognizer(target: self, action: #selector(handleLongPress(_:)))
        longPress.minimumPressDuration = 0.45
        addGestureRecognizer(longPress)

        let twoFingerPan = UIPanGestureRecognizer(target: self, action: #selector(handleTwoFingerScroll(_:)))
        twoFingerPan.minimumNumberOfTouches = 2
        twoFingerPan.maximumNumberOfTouches = 2
        addGestureRecognizer(twoFingerPan)

        let threeFingerTap = UITapGestureRecognizer(target: self, action: #selector(handleThreeFingerTap))
        threeFingerTap.numberOfTouchesRequired = 3
        addGestureRecognizer(threeFingerTap)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func normalized(_ pt: CGPoint) -> (Float, Float) {
        let vw = max(bounds.width, 1)
        let vh = max(bounds.height, 1)
        let viewAspect = vw / vh

        var videoRect = bounds
        if fillScreen {
            if viewAspect > streamAspect {
                let scaledH = vw / streamAspect
                videoRect = CGRect(x: 0, y: (vh - scaledH) / 2, width: vw, height: scaledH)
            } else {
                let scaledW = vh * streamAspect
                videoRect = CGRect(x: (vw - scaledW) / 2, y: 0, width: scaledW, height: vh)
            }
        } else {
            if viewAspect > streamAspect {
                let fittedW = vh * streamAspect
                videoRect = CGRect(x: (vw - fittedW) / 2, y: 0, width: fittedW, height: vh)
            } else {
                let fittedH = vw / streamAspect
                videoRect = CGRect(x: 0, y: (vh - fittedH) / 2, width: vw, height: fittedH)
            }
        }

        let nx = (pt.x - videoRect.minX) / max(videoRect.width, 1)
        let ny = (pt.y - videoRect.minY) / max(videoRect.height, 1)
        return (Float(min(max(nx, 0), 1)), Float(min(max(ny, 0), 1)))
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard event?.allTouches?.count == 1, let t = touches.first else { return }
        let (nx, ny) = normalized(t.location(in: self))
        receiver?.sendTouch(action: .leftDown, x: nx, y: ny)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard event?.allTouches?.count == 1, let t = touches.first else { return }
        let (nx, ny) = normalized(t.location(in: self))
        receiver?.sendTouch(action: .move, x: nx, y: ny)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard event?.allTouches?.count == 1, let t = touches.first else { return }
        let (nx, ny) = normalized(t.location(in: self))
        receiver?.sendTouch(action: .leftUp, x: nx, y: ny)
    }

    @objc private func handleLongPress(_ gr: UILongPressGestureRecognizer) {
        guard gr.state == .began else { return }
        let (nx, ny) = normalized(gr.location(in: self))
        receiver?.sendTouch(action: .rightClick, x: nx, y: ny)
    }

    @objc private func handleTwoFingerScroll(_ gr: UIPanGestureRecognizer) {
        let loc = gr.location(in: self)
        let (nx, ny) = normalized(loc)
        switch gr.state {
        case .began:
            lastScrollPoint = loc
        case .changed:
            if let prev = lastScrollPoint {
                let dx = Float((loc.x - prev.x) / 36.0)
                let dy = Float((loc.y - prev.y) / 36.0)
                receiver?.sendTouch(action: .scroll, x: nx, y: ny, dx: dx, dy: dy)
            }
            lastScrollPoint = loc
        default:
            lastScrollPoint = nil
        }
    }

    @objc private func handleThreeFingerTap() {
        onThreeFingerTap?()
    }
}
