package org.sheprd.remote.ui.pairing

import android.Manifest
import android.annotation.SuppressLint
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import android.util.Size
import android.view.MotionEvent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.FocusMeteringAction
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import org.sheprd.nearby.NearbyComputer
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.PairingState
import org.sheprd.remote.net.BluetoothScanState
import org.sheprd.remote.ui.theme.SheprdColors
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

private const val PAIR_LOG_TAG = "SheprdPair"

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PairSheet(
    fleet: FleetController,
    onDismiss: () -> Unit,
    onOpenDeployServer: () -> Unit = {},
    onOpenSshInstall: () -> Unit = {},
) {
    val pairingState by fleet.pairing.collectAsState()
    val allNearby by fleet.nearby.computers.collectAsState()
    val nearbyComputers = remember(allNearby) { allNearby.filter { it.pairing } }
    val bluetoothState by fleet.nearby.bluetoothState.collectAsState()
    val context = LocalContext.current
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    var mode by remember { mutableIntStateOf(0) } // 0 = QR, 1 = Link, 2 = Nearby
    var linkText by remember { mutableStateOf("") }
    var hasCameraPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED,
        )
    }
    var hasBluetoothPermission by remember { mutableStateOf(fleet.nearby.hasBluetoothPermissions()) }
    var promptedBluetooth by remember { mutableStateOf(false) }

    val cameraLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        hasCameraPermission = granted
    }
    val bluetoothLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) {
        val granted = fleet.nearby.hasBluetoothPermissions()
        hasBluetoothPermission = granted
        if (granted) fleet.nearby.startBluetoothScan()
    }

    fun requestBluetoothPermissions() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            bluetoothLauncher.launch(
                arrayOf(
                    Manifest.permission.BLUETOOTH_SCAN,
                    Manifest.permission.BLUETOOTH_CONNECT,
                ),
            )
        } else {
            fleet.nearby.startBluetoothScan()
        }
    }

    DisposableEffect(Unit) {
        fleet.nearby.startMdns()
        if (fleet.nearby.hasBluetoothPermissions()) {
            fleet.nearby.startBluetoothScan()
        }
        onDispose {
            fleet.nearby.stopAll()
            fleet.resetPairing()
        }
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Pair a Computer", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                IconButton(onClick = onDismiss) { Icon(Icons.Default.Close, contentDescription = "Close") }
            }

            when (val st = pairingState) {
                is PairingState.Claiming -> {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 32.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator()
                        Text("Connecting to ${st.origin}…", style = MaterialTheme.typography.bodyMedium)
                    }
                }

                is PairingState.WaitingApproval -> {
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer),
                    ) {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(20.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Text("Confirm this 6-digit code on ${st.computerName}", style = MaterialTheme.typography.titleSmall)
                            Text(
                                text = st.code.chunked(3).joinToString(" "),
                                style = MaterialTheme.typography.displayMedium.copy(
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.Bold,
                                    letterSpacing = 4.sp,
                                ),
                            )
                            Text("Choose Allow in Sheprd's pairing dialog on your computer.", style = MaterialTheme.typography.bodySmall)
                            CircularProgressIndicator(modifier = Modifier.size(22.dp), strokeWidth = 2.dp)
                        }
                    }
                }

                is PairingState.Paired -> {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 24.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(Icons.Default.CheckCircle, contentDescription = null, tint = SheprdColors.StatusDone, modifier = Modifier.size(48.dp))
                        Text("Paired with ${st.computer.name}", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                        Button(onClick = onDismiss) { Text("Done") }
                    }
                }

                is PairingState.Failed -> {
                    Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer)) {
                        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text("Pairing failed", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onErrorContainer)
                            Text(st.message, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onErrorContainer)
                            TextButton(onClick = { fleet.resetPairing() }) { Text("Try Again") }
                        }
                    }
                }

                PairingState.Idle -> {
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(14.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                Icons.Default.Bolt,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                            )
                            Column(Modifier.weight(1f)) {
                                Text(
                                    "Deploy a Sheprd Server",
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.Bold,
                                )
                                Text(
                                    "Launch a beefy DigitalOcean droplet + private relay in ~2 min, auto-paired.",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                            FilledTonalButton(
                                onClick = {
                                    onDismiss()
                                    onOpenDeployServer()
                                },
                            ) {
                                Text("Deploy")
                            }
                        }
                    }
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(14.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                Icons.Default.Terminal,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                            )
                            Column(Modifier.weight(1f)) {
                                Text(
                                    "Install on an SSH Host",
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.Bold,
                                )
                                Text(
                                    "Install Sheprd on any Linux or macOS machine over SSH and auto-pair.",
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                            FilledTonalButton(
                                onClick = {
                                    onDismiss()
                                    onOpenSshInstall()
                                },
                            ) {
                                Text("Install")
                            }
                        }
                    }
                    Text(
                        "In Sheprd on your computer, open Remote Control → Pair Device.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )

                    val tabs = listOf("Scan QR", "Paste Link", "Nearby (${nearbyComputers.size})")
                    SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                        tabs.forEachIndexed { idx, label ->
                            SegmentedButton(
                                selected = mode == idx,
                                onClick = { mode = idx },
                                shape = SegmentedButtonDefaults.itemShape(idx, tabs.size),
                            ) { Text(label, maxLines = 1) }
                        }
                    }

                    when (mode) {
                        0 -> {
                            if (hasCameraPermission) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .height(260.dp)
                                        .clip(MaterialTheme.shapes.large),
                                ) {
                                    QrScannerPreview(
                                        onCodeScanned = { code ->
                                            fleet.pairWithLink(code)
                                        },
                                    )
                                }
                            } else {
                                Surface(
                                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                                    shape = MaterialTheme.shapes.large,
                                    modifier = Modifier.fillMaxWidth().height(180.dp),
                                ) {
                                    Column(
                                        modifier = Modifier.fillMaxSize().padding(16.dp),
                                        verticalArrangement = Arrangement.Center,
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                    ) {
                                        Icon(Icons.Default.QrCodeScanner, contentDescription = null, modifier = Modifier.size(36.dp))
                                        Spacer(Modifier.height(8.dp))
                                        Button(onClick = { cameraLauncher.launch(Manifest.permission.CAMERA) }) {
                                            Text("Allow Camera to Scan QR")
                                        }
                                    }
                                }
                            }
                        }

                        1 -> {
                            OutlinedTextField(
                                value = linkText,
                                onValueChange = { linkText = it },
                                label = { Text("Pairing link (https://…/pair#t=…&fp=…)") },
                                modifier = Modifier.fillMaxWidth(),
                                minLines = 2,
                                maxLines = 4,
                                trailingIcon = {
                                    IconButton(onClick = { clipboard.getText()?.text?.let { linkText = it } }) {
                                        Icon(Icons.Default.ContentPaste, contentDescription = "Paste")
                                    }
                                },
                            )
                            Button(
                                onClick = { fleet.pairWithLink(linkText) },
                                enabled = linkText.isNotBlank(),
                                modifier = Modifier.fillMaxWidth(),
                            ) { Text("Pair Computer") }
                        }

                        2 -> {
                            LaunchedEffect(hasBluetoothPermission) {
                                if (hasBluetoothPermission) {
                                    fleet.nearby.startBluetoothScan()
                                } else if (!promptedBluetooth) {
                                    promptedBluetooth = true
                                    requestBluetoothPermissions()
                                }
                            }

                            if (!hasBluetoothPermission || bluetoothState == BluetoothScanState.NEEDS_PERMISSION) {
                                Card(
                                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth().padding(12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Icon(Icons.Default.Bluetooth, contentDescription = null)
                                        Text(
                                            "Allow Bluetooth to discover nearby computers when Wi-Fi multicast is blocked.",
                                            style = MaterialTheme.typography.bodySmall,
                                            modifier = Modifier.weight(1f),
                                        )
                                        FilledTonalButton(onClick = { requestBluetoothPermissions() }) {
                                            Text("Allow")
                                        }
                                    }
                                }
                            } else if (bluetoothState == BluetoothScanState.DISABLED) {
                                Text(
                                    "Bluetooth is turned off — searching over Wi-Fi only.",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }

                            if (nearbyComputers.isEmpty()) {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(vertical = 20.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                                    Text(
                                        "Looking over Wi-Fi and Bluetooth LE… Keep the Pair Device dialog open on your computer.",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            } else {
                                LazyColumn(
                                    modifier = Modifier.fillMaxWidth().height(200.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    items(nearbyComputers, key = { it.id }) { pc ->
                                        Card(
                                            onClick = { fleet.pairWithNearby(pc) },
                                            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                                        ) {
                                            Row(
                                                modifier = Modifier.fillMaxWidth().padding(12.dp),
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                            ) {
                                                Icon(
                                                    if (pc.route is NearbyComputer.Route.Bluetooth) Icons.Default.Bluetooth else Icons.Default.Wifi,
                                                    contentDescription = null,
                                                )
                                                Column(Modifier.weight(1f)) {
                                                    Text(pc.name, style = MaterialTheme.typography.titleSmall)
                                                    val transport = if (pc.route is NearbyComputer.Route.Bluetooth) "Bluetooth" else "Same network"
                                                    Text(
                                                        "$transport · FP ${pc.fingerprintPrefix.take(8)}",
                                                        style = MaterialTheme.typography.labelSmall,
                                                        fontFamily = FontFamily.Monospace,
                                                    )
                                                }
                                                FilledTonalButton(onClick = { fleet.pairWithNearby(pc) }) { Text("Pair") }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
    }
}

@SuppressLint("ClickableViewAccessibility")
@Composable
private fun QrScannerPreview(onCodeScanned: (String) -> Unit) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val dispatched = remember { AtomicBoolean(false) }
    val disposed = remember { AtomicBoolean(false) }
    val loggedFrame = remember { AtomicBoolean(false) }
    val executor = remember { Executors.newSingleThreadExecutor() }
    val decoder = remember { QrDecoder() }
    var boundProvider by remember { mutableStateOf<ProcessCameraProvider?>(null) }
    var boundCamera by remember { mutableStateOf<Camera?>(null) }

    DisposableEffect(lifecycleOwner) {
        onDispose {
            disposed.set(true)
            runCatching { boundProvider?.unbindAll() }
            boundProvider = null
            boundCamera = null
            executor.shutdown()
        }
    }

    AndroidView(
        factory = { ctx ->
            val previewView = PreviewView(ctx).apply {
                scaleType = PreviewView.ScaleType.FILL_CENTER
                setOnTouchListener { view, event ->
                    if (event.action == MotionEvent.ACTION_UP) {
                        val camera = boundCamera
                        if (camera != null) {
                            val point = meteringPointFactory.createPoint(event.x, event.y)
                            camera.cameraControl.startFocusAndMetering(
                                FocusMeteringAction.Builder(point).build(),
                            )
                        }
                        view.performClick()
                    }
                    true
                }
            }
            val providerFuture = ProcessCameraProvider.getInstance(ctx)
            providerFuture.addListener(
                {
                    if (disposed.get()) return@addListener
                    val provider = runCatching { providerFuture.get() }.getOrNull() ?: return@addListener
                    boundProvider = provider
                    val preview = Preview.Builder().build().also {
                        it.surfaceProvider = previewView.surfaceProvider
                    }
                    val resolutionSelector = ResolutionSelector.Builder()
                        .setResolutionStrategy(
                            ResolutionStrategy(
                                Size(1280, 720),
                                ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                            ),
                        )
                        .build()
                    val analysis = ImageAnalysis.Builder()
                        .setResolutionSelector(resolutionSelector)
                        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                        .build()
                    analysis.setAnalyzer(executor) { imageProxy ->
                        try {
                            if (!disposed.get() && !dispatched.get()) {
                                val plane = imageProxy.planes[0]
                                if (loggedFrame.compareAndSet(false, true)) {
                                    Log.d(
                                        PAIR_LOG_TAG,
                                        "QR camera frame: ${imageProxy.width}x${imageProxy.height} " +
                                            "rowStride=${plane.rowStride} pixelStride=${plane.pixelStride} " +
                                            "rot=${imageProxy.imageInfo.rotationDegrees}",
                                    )
                                }
                                val text = decoder.decodeYPlane(
                                    buffer = plane.buffer,
                                    width = imageProxy.width,
                                    height = imageProxy.height,
                                    rowStride = plane.rowStride,
                                    pixelStride = plane.pixelStride,
                                )
                                if (text != null && dispatched.compareAndSet(false, true)) {
                                    Log.d(PAIR_LOG_TAG, "QR decoded (${text.length} chars, prefix=${text.substringBefore('#').take(48)})")
                                    previewView.post {
                                        if (!disposed.get()) onCodeScanned(text)
                                    }
                                }
                            }
                        } catch (e: Exception) {
                            Log.w(PAIR_LOG_TAG, "QR analyzer error: ${e.message}")
                        } finally {
                            imageProxy.close()
                        }
                    }
                    runCatching {
                        provider.unbindAll()
                        boundCamera = provider.bindToLifecycle(
                            lifecycleOwner,
                            CameraSelector.DEFAULT_BACK_CAMERA,
                            preview,
                            analysis,
                        )
                    }.onFailure { e ->
                        Log.w(PAIR_LOG_TAG, "Camera bind failed: ${e.message}")
                    }
                },
                ContextCompat.getMainExecutor(ctx),
            )
            previewView
        },
        modifier = Modifier.fillMaxSize(),
    )
}
