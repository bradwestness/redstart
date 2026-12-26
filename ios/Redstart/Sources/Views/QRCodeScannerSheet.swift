import AVFoundation
import SwiftUI

struct QRCodeScannerSheet: View {
    @Environment(\.dismiss) private var dismiss
    let onScanned: (String) -> Void

    @State private var cameraPermissionDenied = false
    @State private var cameraUnavailable = false

    var body: some View {
        NavigationStack {
            ZStack {
                if cameraUnavailable {
                    ContentUnavailableView(
                        "Camera Unavailable",
                        systemImage: "camera.fill",
                        description: Text("Paste your redstart://connect?... pairing URI in Hosts & Settings instead.")
                    )
                } else if cameraPermissionDenied {
                    ContentUnavailableView(
                        "Camera Permission Needed",
                        systemImage: "lock.shield",
                        description: Text("Allow camera access in Settings to scan a Redstart pairing QR code.")
                    )
                } else {
                    QRCameraPreview(
                        onCodeDetected: { payload in
                            onScanned(payload)
                            dismiss()
                        },
                        onUnavailable: { cameraUnavailable = true },
                        onPermissionDenied: { cameraPermissionDenied = true }
                    )
                    .ignoresSafeArea()

                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                        .stroke(.white.opacity(0.85), lineWidth: 2.5)
                        .frame(width: 240, height: 240)
                        .shadow(color: .black.opacity(0.45), radius: 10)
                }
            }
            .navigationTitle("Scan Pairing QR")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
        }
    }
}

private struct QRCameraPreview: UIViewControllerRepresentable {
    let onCodeDetected: (String) -> Void
    let onUnavailable: () -> Void
    let onPermissionDenied: () -> Void

    func makeUIViewController(context: Context) -> QRCameraController {
        let controller = QRCameraController()
        controller.onCodeDetected = onCodeDetected
        controller.onUnavailable = onUnavailable
        controller.onPermissionDenied = onPermissionDenied
        return controller
    }

    func updateUIViewController(_ uiViewController: QRCameraController, context: Context) {}
}

private final class QRCameraController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCodeDetected: ((String) -> Void)?
    var onUnavailable: (() -> Void)?
    var onPermissionDenied: (() -> Void)?

    private let session = AVCaptureSession()
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var didEmitCode = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        checkPermissionsAndConfigure()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if session.isRunning {
            session.stopRunning()
        }
    }

    private func checkPermissionsAndConfigure() {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            configureSession()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { [weak self] granted in
                DispatchQueue.main.async {
                    if granted {
                        self?.configureSession()
                    } else {
                        self?.onPermissionDenied?()
                    }
                }
            }
        default:
            onPermissionDenied?()
        }
    }

    private func configureSession() {
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input)
        else {
            onUnavailable?()
            return
        }
        session.addInput(input)

        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else {
            onUnavailable?()
            return
        }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]

        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        preview.frame = view.bounds
        view.layer.addSublayer(preview)
        previewLayer = preview

        let captureSession = session
        DispatchQueue.global(qos: .userInitiated).async {
            captureSession.startRunning()
        }
    }

    func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        guard !didEmitCode,
              let readable = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
              let payload = readable.stringValue,
              !payload.isEmpty
        else {
            return
        }
        didEmitCode = true
        session.stopRunning()
        onCodeDetected?(payload)
    }
}
