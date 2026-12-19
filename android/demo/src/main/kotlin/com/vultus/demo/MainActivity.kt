package com.vultus.demo

import android.Manifest
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.util.TypedValue
import android.view.Gravity
import android.view.Surface
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraInfoUnavailableException
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.core.UseCaseGroup
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import com.vultus.demo.camera.ImageProxyFrameExtractor
import com.vultus.demo.model.AssetModelProvisioner
import com.vultus.demo.ui.FaceOverlayView
import com.vultus.sdk.VultusEngine
import com.vultus.sdk.VultusSdk
import java.util.Locale
import com.vultus.demo.autocapture.AutoCaptureCoordinator
import com.vultus.demo.autocapture.AutoCapturePhase
import com.vultus.demo.autocapture.AutoCaptureUiState
import com.vultus.demo.autocapture.BindResult
import com.vultus.demo.autocapture.CameraBindGuard
import com.vultus.demo.autocapture.LatestStatePublisher
import com.vultus.demo.autocapture.FrameIntegrityConsumer
import com.vultus.demo.autocapture.FramingHint
import com.vultus.demo.autocapture.StopReason
import com.vultus.sdk.AutoCaptureConfig
import com.vultus.sdk.CaptureIssue
import java.util.concurrent.ExecutorService
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.Executors

/**
 * PoC Activity wiring CameraX front preview (`FILL_CENTER`) + `YUV_420_888` `ImageAnalysis`
 * to [VultusEngine.loadDetector] and [VultusEngine.analyzeFrame] (`AC1`–`AC4`).
 *
 * Scope T09c (`REQ-LEG-005`): local in-memory BlazeFace face detection only (no SFace, embeddings,
 * 1:1 verification, enrollment, quality, liveness, audio, recording, or network telemetry).
 */
class MainActivity : ComponentActivity() {
    private lateinit var previewView: PreviewView
    private lateinit var faceOverlayView: FaceOverlayView
    private lateinit var previewPlaceholder: LinearLayout
    private lateinit var placeholderTitle: TextView
    private lateinit var placeholderDetail: TextView
    private lateinit var previewCardBorder: GradientDrawable

    private lateinit var statusTitleText: TextView
    private lateinit var statusDetailText: TextView
    private lateinit var facesPillValue: TextView
    private lateinit var confidencePillValue: TextView
    private lateinit var latencyPillValue: TextView
    private lateinit var fpsPillValue: TextView

    private lateinit var warmupValueText: TextView
    private lateinit var samplesValueText: TextView
    private lateinit var percentilesValueText: TextView
    private lateinit var resolutionValueText: TextView
    private lateinit var errorsDropsValueText: TextView
    private lateinit var totalAcceptedValueText: TextView
    private lateinit var coreVersionText: TextView

    private lateinit var startButton: Button
    private lateinit var stopButton: Button
    private lateinit var settingsButton: Button

    private lateinit var analysisExecutor: ExecutorService
    private lateinit var controller: CaptureSessionController

    // T16: explicit experimental automatic-capture mode; continuous detection stays the default.
    private lateinit var autoCoordinator: AutoCaptureCoordinator
    private lateinit var autoTicker: ScheduledExecutorService
    private lateinit var modeDetectionButton: Button
    private lateinit var modeAutoButton: Button
    private lateinit var autoCard: LinearLayout
    private lateinit var autoTitleText: TextView
    private lateinit var autoGuidanceText: TextView
    private lateinit var autoCountersText: TextView
    private var autoCaptureMode: Boolean = false
    private lateinit var bindGuard: CameraBindGuard

    // Render the state current when the main-thread task runs, never a queued stale snapshot.
    private val postToMain: (Runnable) -> Unit = { task ->
        runOnUiThread { if (!isDestroyed) task.run() }
    }
    private val controllerUi = LatestStatePublisher(postToMain, { controller.currentState() }) { renderState(it) }
    private val autoUi = LatestStatePublisher(postToMain, { autoCoordinator.currentState() }) { renderAutoCapture(it) }

    private var detectorEngine: VultusEngine? = null
    private var cameraProvider: ProcessCameraProvider? = null
    private var imageAnalysis: ImageAnalysis? = null
    private var pendingPermissionToken: Long = 0L
    private var resumeAfterRotation: Boolean = false
    private var wasCapturingOnConfigChange: Boolean = false

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val token = pendingPermissionToken
        val shouldShowRationale = shouldShowRequestPermissionRationale(Manifest.permission.CAMERA)
        val shouldBind = controller.onPermissionResult(
            requestToken = token,
            granted = granted,
            shouldShowRationale = shouldShowRationale,
        )
        if (shouldBind) {
            startCameraBind(token)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)

        resumeAfterRotation = savedInstanceState?.getBoolean(KEY_RESUME_AFTER_ROTATION, false) == true
        autoCaptureMode = savedInstanceState?.getBoolean(KEY_AUTO_CAPTURE_MODE, false) == true

        analysisExecutor = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "vultus-camerax-analysis").apply { isDaemon = true }
        }

        controller = CaptureSessionController(
            adapter = VultusFrameAdapter(RealVultusPreprocessor),
            modelReady = false,
            initialModelError = getString(R.string.detail_model_loading),
            isDetectorMode = true,
            onUiStateChanged = { controllerUi.notifyChanged() },
        )

        autoCoordinator = AutoCaptureCoordinator(
            config = AUTO_CAPTURE_CONFIG,
            consumer = FrameIntegrityConsumer(RealVultusPreprocessor),
            onUiStateChanged = { autoUi.notifyChanged() },
            onTerminal = { generation, _ ->
                runOnUiThread {
                    if (!isDestroyed && generation == controller.currentSessionId()) {
                        controller.stopCapture(byUser = false)
                        releaseCameraResources()
                    }
                }
            },
        )
        bindGuard = CameraBindGuard(controller, autoCoordinator)
        autoTicker = Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "vultus-auto-capture-clock").apply { isDaemon = true }
        }
        autoTicker.scheduleWithFixedDelay(
            { autoCoordinator.tick() },
            AUTO_TICK_MS,
            AUTO_TICK_MS,
            TimeUnit.MILLISECONDS,
        )

        buildLayout()
        // After buildLayout: the coordinator renders synchronously on the main thread.
        if (savedInstanceState?.getBoolean(KEY_AUTO_INTERRUPTED_BY_ROTATION, false) == true) {
            autoCoordinator.showInterrupted(StopReason.ROTATION)
        }
        loadCoreVersionSafely()
        renderState(controller.currentState())
        renderAutoCapture(autoCoordinator.currentState())
        provisionDetectorAsync()
    }

    override fun onStart() {
        super.onStart()
        tryResumeAfterRotation()
    }

    override fun onResume() {
        super.onResume()
        if (hasCameraPermission()) {
            controller.onPermissionGrantedInSettings()
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        // Automatic capture never resumes by itself after rotation; it needs an explicit start.
        val shouldResume = !autoCaptureMode && isChangingConfigurations &&
            (wasCapturingOnConfigChange || controller.currentState().isCapturing)
        outState.putBoolean(KEY_RESUME_AFTER_ROTATION, shouldResume)
        outState.putBoolean(KEY_AUTO_CAPTURE_MODE, autoCaptureMode)
        val auto = autoCoordinator.currentState()
        outState.putBoolean(
            KEY_AUTO_INTERRUPTED_BY_ROTATION,
            (auto.phase == AutoCapturePhase.INTERRUPTED && auto.stopReason == StopReason.ROTATION) ||
                // API < 28 saves state before onStop closes the session.
                (isChangingConfigurations && auto.phase in ACTIVE_AUTO_PHASES),
        )
    }

    override fun onStop() {
        super.onStop()
        val wasActiveOrStarting = controller.currentState().isCapturing
        wasCapturingOnConfigChange = isChangingConfigurations && wasActiveOrStarting
        autoCoordinator.stop(if (isChangingConfigurations) StopReason.ROTATION else StopReason.LIFECYCLE)
        controller.stopCapture(byUser = false)
        releaseCameraResources()
    }

    override fun onDestroy() {
        super.onDestroy()
        autoTicker.shutdownNow()
        autoCoordinator.release()
        controller.stopCapture(byUser = false)
        releaseCameraResources()
        val eng = detectorEngine
        detectorEngine = null
        eng?.close()
        analysisExecutor.shutdownNow()
    }

    private fun provisionDetectorAsync() {
        analysisExecutor.execute {
            try {
                val engine = AssetModelProvisioner.provisionAndLoadDetector(applicationContext)
                if (isDestroyed) {
                    engine.close()
                    return@execute
                }
                detectorEngine = engine
                val analyzerAdapter = VultusFrameAdapter(EngineFrameAnalyzer(engine))
                controller.updateEngineAdapter(
                    newAdapter = analyzerAdapter,
                    isDetectorMode = true,
                    modelError = null,
                )
                runOnUiThread {
                    if (!isDestroyed) {
                        tryResumeAfterRotation()
                    }
                }
            } catch (e: ModelProvisionError) {
                if (!isDestroyed) {
                    controller.updateEngineAdapter(
                        newAdapter = null,
                        isDetectorMode = true,
                        modelError = e.message,
                    )
                }
            } catch (_: Throwable) {
                if (!isDestroyed) {
                    controller.updateEngineAdapter(
                        newAdapter = null,
                        isDetectorMode = true,
                        modelError = getString(R.string.detail_model_error_default),
                    )
                }
            }
        }
    }

    private fun tryResumeAfterRotation() {
        if (!resumeAfterRotation) return
        if (!controller.currentState().modelReady) return
        if (!hasCameraPermission()) {
            resumeAfterRotation = false
            return
        }
        resumeAfterRotation = false
        val token = controller.onConfigurationRotationResume(hasCameraPermission = true) ?: return
        previewView.post {
            if (!isDestroyed && lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
                startCameraBind(token)
            }
        }
    }

    private fun buildLayout() {
        val bgColor = Color.parseColor("#0A0F1C")
        val cardBg = Color.parseColor("#141C2E")
        val pillBg = Color.parseColor("#1C2740")
        val textPrimary = Color.parseColor("#F8FAFC")
        val textSecondary = Color.parseColor("#CBD5E1")
        val accentBlue = Color.parseColor("#1F8FE0")
        val accentInfo = Color.parseColor("#73C7FA")
        val stopBg = Color.parseColor("#3B1B24")
        val stopStroke = Color.parseColor("#F57373")
        val pad = dp(16)

        val rootScroll = ScrollView(this).apply {
            setBackgroundColor(bgColor)
            isFillViewport = true
            clipToPadding = true
        }

        val container = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
        }

        ViewCompat.setOnApplyWindowInsetsListener(rootScroll) { view, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
            )
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }

        // Header bar with transparent Vultus logo + title + notices info button
        val headerBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }

        val logoView = ImageView(this).apply {
            setImageResource(R.drawable.vultus_logo)
            scaleType = ImageView.ScaleType.FIT_CENTER
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            layoutParams = LinearLayout.LayoutParams(dp(44), dp(44)).apply {
                marginEnd = dp(12)
            }
        }
        headerBar.addView(logoView)

        val titleCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        val titleView = TextView(this).apply {
            text = getString(R.string.title_header)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 19f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(textPrimary)
        }
        val subtitleView = TextView(this).apply {
            text = getString(R.string.subtitle_header)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(textSecondary)
        }
        titleCol.addView(titleView)
        titleCol.addView(subtitleView)
        headerBar.addView(titleCol)

        val noticesButton = ImageButton(this).apply {
            setImageResource(android.R.drawable.ic_dialog_info)
            setColorFilter(accentInfo)
            background = roundedShape(Color.parseColor("#182338"), dp(12).toFloat(), null, 0)
            contentDescription = getString(R.string.cd_notices_button)
            minimumWidth = dp(48)
            minimumHeight = dp(48)
            layoutParams = LinearLayout.LayoutParams(dp(48), dp(48))
            setOnClickListener { showNoticesDialog() }
        }
        headerBar.addView(noticesButton)
        container.addView(headerBar)

        // Prominent preview card with PreviewView + FaceOverlayView + inactive placeholder
        val isLandscape = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
        val previewHeight = if (isLandscape) dp(250) else dp(340)

        previewCardBorder = roundedShape(Color.parseColor("#0F172A"), dp(16).toFloat(), accentBlue, dp(2))
        val previewFrame = FrameLayout(this).apply {
            background = previewCardBorder
            clipToOutline = true
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                previewHeight,
            ).apply { bottomMargin = dp(12) }
        }

        previewView = PreviewView(this).apply {
            contentDescription = getString(R.string.cd_preview_view)
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
            scaleType = PreviewView.ScaleType.FILL_CENTER
            setBackgroundColor(Color.parseColor("#0F172A"))
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        previewFrame.addView(previewView)

        faceOverlayView = FaceOverlayView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        previewFrame.addView(faceOverlayView)

        previewPlaceholder = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            background = roundedShape(Color.parseColor("#E00D1424"), dp(14).toFloat(), null, 0)
            setPadding(dp(18), dp(18), dp(18), dp(18))
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            ).apply {
                val m = dp(16)
                setMargins(m, m, m, m)
            }
        }
        placeholderTitle = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(textPrimary)
            gravity = Gravity.CENTER
            setPadding(0, 0, 0, dp(6))
        }
        placeholderDetail = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTextColor(textSecondary)
            gravity = Gravity.CENTER
        }
        previewPlaceholder.addView(placeholderTitle)
        previewPlaceholder.addView(placeholderDetail)
        previewFrame.addView(previewPlaceholder)
        container.addView(previewFrame)

        // Mode selector (T16)
        val modeRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(8) }
        }
        modeDetectionButton = buildModeButton(getString(R.string.mode_detection), getString(R.string.cd_mode_detection), addMarginEnd = true) {
            selectMode(auto = false)
        }
        modeAutoButton = buildModeButton(getString(R.string.mode_auto_capture), getString(R.string.cd_mode_auto_capture), addMarginEnd = false) {
            selectMode(auto = true)
        }
        modeRow.addView(modeDetectionButton)
        modeRow.addView(modeAutoButton)
        container.addView(modeRow)

        // Controls row
        val controlsRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(8) }
        }

        startButton = Button(this).apply {
            text = getString(R.string.btn_start_capture)
            contentDescription = getString(R.string.cd_start_button)
            setTextColor(textPrimary)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTypeface(null, Typeface.BOLD)
            background = roundedShape(accentBlue, dp(12).toFloat(), null, 0)
            minimumHeight = dp(48)
            isAllCaps = false
            setPadding(dp(12), dp(10), dp(12), dp(10))
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dp(8)
            }
            setOnClickListener { handleStartOrResumeClick() }
        }
        controlsRow.addView(startButton)

        stopButton = Button(this).apply {
            text = getString(R.string.btn_stop_capture)
            contentDescription = getString(R.string.cd_stop_button)
            setTextColor(textPrimary)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTypeface(null, Typeface.BOLD)
            background = roundedShape(stopBg, dp(12).toFloat(), stopStroke, dp(1))
            minimumHeight = dp(48)
            isAllCaps = false
            setPadding(dp(12), dp(10), dp(12), dp(10))
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            setOnClickListener { handleStopClick() }
        }
        controlsRow.addView(stopButton)
        container.addView(controlsRow)

        settingsButton = Button(this).apply {
            text = getString(R.string.btn_open_settings)
            contentDescription = getString(R.string.cd_settings_button)
            setTextColor(Color.parseColor("#0A0F1C"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setTypeface(null, Typeface.BOLD)
            background = roundedShape(Color.parseColor("#F5B847"), dp(12).toFloat(), null, 0)
            minimumHeight = dp(48)
            isAllCaps = false
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(10) }
            setOnClickListener { openAppSettings() }
        }
        container.addView(settingsButton)

        // Automatic capture card (T16, experimental)
        autoCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedShape(cardBg, dp(14).toFloat(), Color.parseColor("#F5B847"), dp(1))
            setPadding(dp(14), dp(14), dp(14), dp(14))
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }
        autoCard.addView(TextView(this).apply {
            text = getString(R.string.auto_card_title)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(Color.parseColor("#F5B847"))
            setPadding(0, 0, 0, dp(4))
        })
        autoTitleText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(textPrimary)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            setPadding(0, 0, 0, dp(4))
        }
        autoGuidanceText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTextColor(textPrimary)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            setPadding(0, 0, 0, dp(6))
        }
        autoCountersText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(textSecondary)
            setPadding(0, 0, 0, dp(6))
        }
        autoCard.addView(autoTitleText)
        autoCard.addView(autoGuidanceText)
        autoCard.addView(autoCountersText)
        autoCard.addView(TextView(this).apply {
            text = getString(R.string.auto_disclaimer)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
        })
        container.addView(autoCard)

        // Live status + pills card
        val statusCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedShape(cardBg, dp(14).toFloat(), null, 0)
            setPadding(dp(14), dp(14), dp(14), dp(14))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }

        statusTitleText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(accentInfo)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            setPadding(0, 0, 0, dp(4))
        }
        statusCard.addView(statusTitleText)

        statusDetailText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(textSecondary)
            setPadding(0, 0, 0, dp(10))
        }
        statusCard.addView(statusDetailText)

        val pillsRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }
        val (facesBox, facesVal) = buildMetricPill(getString(R.string.pill_faces_label), pillBg, textSecondary, textPrimary, addMarginEnd = true)
        val (confBox, confVal) = buildMetricPill(getString(R.string.pill_confidence_label), pillBg, textSecondary, textPrimary, addMarginEnd = true)
        val (latBox, latVal) = buildMetricPill(getString(R.string.pill_latency_label), pillBg, textSecondary, textPrimary, addMarginEnd = true)
        val (fpsBox, fpsVal) = buildMetricPill(getString(R.string.pill_fps_label), pillBg, textSecondary, textPrimary, addMarginEnd = false)
        facesPillValue = facesVal
        confidencePillValue = confVal
        latencyPillValue = latVal
        fpsPillValue = fpsVal
        pillsRow.addView(facesBox)
        pillsRow.addView(confBox)
        pillsRow.addView(latBox)
        pillsRow.addView(fpsBox)
        statusCard.addView(pillsRow)
        container.addView(statusCard)

        // Session metrics card (30 warmup + 300 samples)
        val metricsCard = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedShape(cardBg, dp(14).toFloat(), null, 0)
            setPadding(dp(14), dp(14), dp(14), dp(14))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }

        val metricsHeader = TextView(this).apply {
            text = getString(R.string.metrics_section_title)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(textPrimary)
            setPadding(0, 0, 0, dp(8))
        }
        metricsCard.addView(metricsHeader)

        warmupValueText = addMetricRow(metricsCard, getString(R.string.metrics_warmup_label), textSecondary, textPrimary)
        samplesValueText = addMetricRow(metricsCard, getString(R.string.metrics_samples_label), textSecondary, textPrimary)
        percentilesValueText = addMetricRow(metricsCard, getString(R.string.metrics_percentiles_label), textSecondary, textPrimary)
        resolutionValueText = addMetricRow(metricsCard, getString(R.string.metrics_resolution_label), textSecondary, textPrimary)
        errorsDropsValueText = addMetricRow(metricsCard, getString(R.string.metrics_errors_drops_label), textSecondary, textPrimary)
        totalAcceptedValueText = addMetricRow(metricsCard, getString(R.string.metrics_total_label), textSecondary, textPrimary)

        coreVersionText = TextView(this).apply {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
            setPadding(0, dp(6), 0, 0)
        }
        metricsCard.addView(coreVersionText)
        container.addView(metricsCard)

        // Privacy footer
        val footerTitle = TextView(this).apply {
            text = getString(R.string.disclaimer_poc_title)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTypeface(null, Typeface.BOLD)
            setTextColor(textPrimary)
            setPadding(0, dp(2), 0, dp(2))
        }
        val footerBody = TextView(this).apply {
            text = getString(R.string.disclaimer_poc)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
        }
        val explanationBody = TextView(this).apply {
            text = getString(R.string.explanation_text)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(textSecondary)
            setPadding(0, dp(6), 0, 0)
        }
        container.addView(footerTitle)
        container.addView(footerBody)
        container.addView(explanationBody)

        rootScroll.addView(container)
        setContentView(rootScroll)
    }

    private fun buildModeButton(
        label: String,
        description: String,
        addMarginEnd: Boolean,
        onClick: () -> Unit,
    ): Button = Button(this).apply {
        text = label
        contentDescription = description
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
        isAllCaps = false
        minimumHeight = dp(48)
        setPadding(dp(8), dp(8), dp(8), dp(8))
        layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
            if (addMarginEnd) marginEnd = dp(8)
        }
        setOnClickListener { onClick() }
    }

    private fun renderModeButtons(capturing: Boolean) {
        val selectedBg = Color.parseColor("#1F8FE0")
        val idleBg = Color.parseColor("#1C2740")
        for ((button, selected) in listOf(modeDetectionButton to !autoCaptureMode, modeAutoButton to autoCaptureMode)) {
            button.background = roundedShape(if (selected) selectedBg else idleBg, dp(12).toFloat(), null, 0)
            button.setTextColor(Color.parseColor(if (selected) "#F8FAFC" else "#CBD5E1"))
            button.isSelected = selected
            button.isEnabled = !capturing
            button.alpha = if (capturing && !selected) 0.45f else 1.0f
        }
    }

    private fun renderAutoCapture(auto: AutoCaptureUiState) {
        autoCard.visibility = if (autoCaptureMode) View.VISIBLE else View.GONE
        if (!autoCaptureMode) return
        autoTitleText.text = getString(
            when (auto.phase) {
                AutoCapturePhase.INACTIVE -> R.string.auto_phase_inactive
                AutoCapturePhase.SEARCHING -> R.string.auto_phase_searching
                AutoCapturePhase.GUIDING -> R.string.auto_phase_guiding
                AutoCapturePhase.PROCESSING -> R.string.auto_phase_processing
                AutoCapturePhase.CAPTURED -> R.string.auto_phase_captured
                AutoCapturePhase.TIMED_OUT -> R.string.auto_phase_timed_out
                AutoCapturePhase.ATTEMPTS_EXHAUSTED -> R.string.auto_phase_exhausted
                AutoCapturePhase.INTERRUPTED -> R.string.auto_phase_interrupted
                AutoCapturePhase.ERROR -> R.string.auto_phase_error
            },
        )
        autoGuidanceText.text = when (auto.phase) {
            AutoCapturePhase.INACTIVE -> getString(R.string.auto_detail_inactive)
            AutoCapturePhase.SEARCHING, AutoCapturePhase.GUIDING -> guidanceText(auto)
            AutoCapturePhase.PROCESSING -> getString(R.string.auto_phase_processing)
            AutoCapturePhase.CAPTURED -> getString(R.string.auto_detail_captured)
            AutoCapturePhase.TIMED_OUT -> getString(R.string.auto_detail_timed_out)
            AutoCapturePhase.ATTEMPTS_EXHAUSTED -> getString(R.string.auto_detail_exhausted)
            AutoCapturePhase.INTERRUPTED -> getString(
                when (auto.stopReason) {
                    StopReason.ROTATION -> R.string.auto_detail_interrupted_rotation
                    StopReason.LIFECYCLE -> R.string.auto_detail_interrupted_lifecycle
                    else -> R.string.auto_detail_interrupted_user
                },
            )
            AutoCapturePhase.ERROR -> auto.errorMessage ?: getString(R.string.auto_phase_error)
        }
        val counters = getString(R.string.auto_counters_fmt, auto.attemptsUsed, auto.maxAttempts, auto.selectedFrames)
        autoCountersText.text = auto.remainingMs?.let {
            counters + "\n" + getString(R.string.auto_remaining_fmt, (it + 999L) / 1000L)
        } ?: counters
        renderStartButton(controller.currentState())
    }

    private fun guidanceText(auto: AutoCaptureUiState): String {
        if (auto.assessmentUnavailable) return getString(R.string.auto_guidance_unavailable)
        if (auto.issues.isEmpty()) return getString(R.string.auto_detail_searching)
        return auto.issues.joinToString("\n") { issue ->
            when (issue) {
                CaptureIssue.FACE_OUT_OF_FRAME -> getString(
                    if (FramingHint.CENTER_FACE in auto.hints) R.string.auto_guidance_center else R.string.auto_guidance_position,
                )
                CaptureIssue.MULTIPLE_FACES -> getString(R.string.auto_guidance_multiple)
                CaptureIssue.INADEQUATE_DISTANCE -> getString(
                    when {
                        FramingHint.MOVE_CLOSER in auto.hints -> R.string.auto_guidance_closer
                        FramingHint.MOVE_AWAY in auto.hints -> R.string.auto_guidance_away
                        else -> R.string.auto_guidance_distance
                    },
                )
                CaptureIssue.QUALITY_BELOW_THRESHOLD -> getString(R.string.auto_guidance_framing)
                else -> getString(R.string.auto_guidance_other, issue.guidanceCode)
            }
        }
    }

    private fun renderStartButton(state: CaptureUiState) {
        startButton.text = when (state.status) {
            CaptureStatus.PERMISSION_DENIED -> getString(R.string.btn_grant_and_start)
            CaptureStatus.CAMERA_UNAVAILABLE, CaptureStatus.ANALYSIS_ERROR ->
                getString(R.string.btn_retry_camera)
            else -> when {
                !autoCaptureMode -> getString(R.string.btn_start_capture)
                autoCoordinator.currentState().phase == AutoCapturePhase.INACTIVE ->
                    getString(R.string.btn_start_auto_capture)
                else -> getString(R.string.btn_new_auto_capture)
            }
        }
    }

    private fun buildMetricPill(
        label: String,
        bgColor: Int,
        labelColor: Int,
        valueColor: Int,
        addMarginEnd: Boolean,
    ): Pair<LinearLayout, TextView> {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedShape(bgColor, dp(8).toFloat(), null, 0)
            setPadding(dp(8), dp(8), dp(8), dp(8))
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                if (addMarginEnd) {
                    marginEnd = dp(6)
                }
            }
        }
        val title = TextView(this).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setTextColor(labelColor)
        }
        val value = TextView(this).apply {
            text = getString(R.string.value_dash)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTypeface(Typeface.MONOSPACE, Typeface.BOLD)
            setTextColor(valueColor)
        }
        box.addView(title)
        box.addView(value)
        return box to value
    }

    private fun addMetricRow(
        parent: LinearLayout,
        label: String,
        labelColor: Int,
        valueColor: Int,
    ): TextView {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(4) }
        }
        val labelView = TextView(this).apply {
            text = label
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setTextColor(labelColor)
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        val valueView = TextView(this).apply {
            text = getString(R.string.value_dash)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            typeface = Typeface.MONOSPACE
            setTextColor(valueColor)
            gravity = Gravity.END
        }
        row.addView(labelView)
        row.addView(valueView)
        parent.addView(row)
        return valueView
    }

    private fun roundedShape(
        fillColor: Int,
        radiusPx: Float,
        strokeColor: Int?,
        strokeWidthPx: Int,
    ): GradientDrawable = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = radiusPx
        setColor(fillColor)
        if (strokeColor != null && strokeWidthPx > 0) {
            setStroke(strokeWidthPx, strokeColor)
        }
    }

    private fun showNoticesDialog() {
        val body = getString(
            R.string.notices_dialog_body,
            BlazeFaceModelRegistry.MODEL_DISPLAY_NAME,
            BlazeFaceModelRegistry.FILE_NAME,
            BlazeFaceModelRegistry.LICENSE_IDENTIFIER,
            BlazeFaceModelRegistry.EXPECTED_SHA256_HEX,
        )
        AlertDialog.Builder(this)
            .setTitle(R.string.notices_dialog_title)
            .setMessage(body)
            .setPositiveButton(R.string.notices_dialog_close, null)
            .show()
    }

    private fun loadCoreVersionSafely() {
        val versionLabel = try {
            VultusSdk.coreVersion()
        } catch (_: Throwable) {
            "indisponível"
        }
        coreVersionText.text = getString(R.string.metrics_core_version_fmt, versionLabel)
    }

    private fun handleStartOrResumeClick() {
        val (action, token) = controller.onUserStartRequested(hasCameraPermission())
        when (action) {
            StartAction.REQUEST_PERMISSION -> {
                pendingPermissionToken = token
                permissionLauncher.launch(Manifest.permission.CAMERA)
            }
            StartAction.SHOW_SETTINGS_REQUIRED, StartAction.MODEL_ERROR_BLOCKED -> {
                renderState(controller.currentState())
            }
            StartAction.BIND_CAMERA -> {
                startCameraBind(token)
            }
        }
    }

    private fun handleStopClick() {
        autoCoordinator.stop(StopReason.USER)
        controller.stopCapture(byUser = true)
        releaseCameraResources()
    }

    private fun selectMode(auto: Boolean) {
        if (controller.currentState().isCapturing || auto == autoCaptureMode) return
        autoCaptureMode = auto
        renderState(controller.currentState())
        renderAutoCapture(autoCoordinator.currentState())
    }

    private fun openAppSettings() {
        val intent = Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.fromParts("package", packageName, null),
        )
        startActivity(intent)
    }

    private fun hasCameraPermission(): Boolean = ContextCompat.checkSelfPermission(
        this,
        Manifest.permission.CAMERA,
    ) == PackageManager.PERMISSION_GRANTED

    private fun startCameraBind(token: Long) {
        if (!previewView.isLaidOut) {
            previewView.post {
                if (!isDestroyed && lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
                    startCameraBind(token)
                }
            }
            return
        }

        val providerFuture = ProcessCameraProvider.getInstance(this)
        providerFuture.addListener(
            {
                if (isDestroyed || !lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
                    return@addListener
                }
                if (!controller.canBindCamera(token)) {
                    return@addListener
                }

                val provider = try {
                    providerFuture.get()
                } catch (_: Throwable) {
                    controller.onCameraInitializationError(
                        token = token,
                        safeMessage = "Não foi possível inicializar o provedor da câmera.",
                    )
                    return@addListener
                }

                val hasFrontCamera = try {
                    provider.hasCamera(CameraSelector.DEFAULT_FRONT_CAMERA)
                } catch (_: CameraInfoUnavailableException) {
                    false
                }
                if (!hasFrontCamera) {
                    provider.unbindAll()
                    controller.onCameraUnavailable(token)
                    return@addListener
                }

                val autoForThisSession = autoCaptureMode
                val result = bindGuard.bind(token, autoForThisSession) { activeSessionId ->
                    releaseCameraResources()
                    provider.unbindAll()

                    val targetRotation = previewView.display?.rotation ?: Surface.ROTATION_0
                    val preview = Preview.Builder()
                        .setTargetRotation(targetRotation)
                        .build()
                        .apply {
                            surfaceProvider = previewView.surfaceProvider
                        }

                    val analysis = ImageAnalysis.Builder()
                        .setTargetRotation(targetRotation)
                        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                        .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_YUV_420_888)
                        .build()

                    analysis.setAnalyzer(analysisExecutor) { imageProxy ->
                        val hook: ((RawCameraFrame, PreprocessedFrameOutcome) -> Unit)? =
                            if (autoForThisSession) {
                                { raw, outcome -> autoCoordinator.onAnalyzed(activeSessionId, raw, outcome) }
                            } else {
                                null
                            }
                        controller.analyzeCloseable(activeSessionId, imageProxy, hook) {
                            ImageProxyFrameExtractor.extract(imageProxy)
                        }
                    }

                    // Recorded before binding so a failed bind still clears the analyzer.
                    cameraProvider = provider
                    imageAnalysis = analysis

                    val viewPort = previewView.viewPort
                    if (viewPort != null) {
                        val useCaseGroup = UseCaseGroup.Builder()
                            .addUseCase(preview)
                            .addUseCase(analysis)
                            .setViewPort(viewPort)
                            .build()
                        provider.bindToLifecycle(
                            this,
                            CameraSelector.DEFAULT_FRONT_CAMERA,
                            useCaseGroup,
                        )
                    } else {
                        provider.bindToLifecycle(
                            this,
                            CameraSelector.DEFAULT_FRONT_CAMERA,
                            preview,
                            analysis,
                        )
                    }
                }
                if (result is BindResult.AutoStartFailed || result is BindResult.BindFailed) {
                    // Nothing stays bound after a failed auto start or bind. A stale result
                    // touches nothing: a newer session may own the camera.
                    releaseCameraResources()
                    provider.unbindAll()
                }
            },
            ContextCompat.getMainExecutor(this),
        )
    }

    private fun releaseCameraResources() {
        imageAnalysis?.clearAnalyzer()
        imageAnalysis = null
        cameraProvider?.unbindAll()
    }

    private fun renderState(state: CaptureUiState) {
        val statusTitle = when (state.status) {
            CaptureStatus.AWAITING_ACTION -> getString(R.string.status_awaiting)
            CaptureStatus.STARTING -> getString(R.string.status_starting)
            CaptureStatus.ACTIVE -> getString(R.string.status_active)
            CaptureStatus.STOPPED -> getString(R.string.status_stopped)
            CaptureStatus.PERMISSION_DENIED -> if (state.permissionBlocked) {
                getString(R.string.status_permission_denied_permanent)
            } else {
                getString(R.string.status_permission_denied)
            }
            CaptureStatus.CAMERA_UNAVAILABLE -> getString(R.string.status_camera_unavailable)
            CaptureStatus.MODEL_ERROR -> getString(R.string.status_model_error)
            CaptureStatus.ANALYSIS_ERROR -> getString(R.string.status_analysis_error)
        }

        val statusDetail = when (state.status) {
            CaptureStatus.AWAITING_ACTION -> getString(R.string.detail_awaiting)
            CaptureStatus.STARTING -> getString(R.string.detail_starting)
            CaptureStatus.ACTIVE -> getString(R.string.detail_active)
            CaptureStatus.STOPPED -> getString(R.string.detail_stopped)
            CaptureStatus.PERMISSION_DENIED -> if (state.permissionBlocked) {
                getString(R.string.detail_permission_denied_permanent)
            } else {
                getString(R.string.detail_permission_denied)
            }
            CaptureStatus.CAMERA_UNAVAILABLE -> state.errorMessage ?: getString(R.string.detail_camera_unavailable)
            CaptureStatus.MODEL_ERROR -> state.errorMessage ?: getString(R.string.detail_model_error_default)
            CaptureStatus.ANALYSIS_ERROR -> state.errorMessage ?: "Erro desconhecido durante análise."
        }

        val accentColor = when (state.status) {
            CaptureStatus.ACTIVE -> Color.parseColor("#38D69E")
            CaptureStatus.MODEL_ERROR,
            CaptureStatus.PERMISSION_DENIED,
            CaptureStatus.ANALYSIS_ERROR,
            -> Color.parseColor("#F57373")
            CaptureStatus.CAMERA_UNAVAILABLE -> Color.parseColor("#F5B847")
            else -> Color.parseColor("#73C7FA")
        }

        previewCardBorder.setStroke(dp(2), accentColor)
        statusTitleText.setTextColor(accentColor)
        statusTitleText.text = statusTitle
        statusDetailText.text = statusDetail

        if (state.status == CaptureStatus.ACTIVE) {
            previewPlaceholder.visibility = View.GONE
            faceOverlayView.visibility = View.VISIBLE
            faceOverlayView.updateDetection(
                box = state.topBox,
                confidence = state.topConfidence,
                sensorWidth = state.sensorWidth,
                sensorHeight = state.sensorHeight,
                rotationDegrees = state.rotationDegrees,
                analyzedCrop = state.analyzedCrop,
                previewCrop = state.previewCrop,
                isPreviewMirrored = true,
            )
        } else {
            faceOverlayView.clear()
            faceOverlayView.visibility = View.GONE
            previewPlaceholder.visibility = View.VISIBLE
            placeholderTitle.text = statusTitle
            placeholderDetail.text = statusDetail
        }

        val m = state.metrics
        facesPillValue.text = if (state.status == CaptureStatus.ACTIVE || m.totalAccepted > 0L) {
            state.facesDetected.toString()
        } else {
            getString(R.string.value_dash)
        }
        confidencePillValue.text = state.topConfidence?.let {
            String.format(Locale.US, getString(R.string.value_percent_fmt), it * 100f)
        } ?: getString(R.string.value_dash)
        latencyPillValue.text = m.lastLatencyMs?.let {
            String.format(Locale.US, getString(R.string.value_ms_fmt), it)
        } ?: getString(R.string.value_dash)
        fpsPillValue.text = m.processedFps?.let {
            String.format(Locale.US, getString(R.string.value_fps_fmt), it)
        } ?: getString(R.string.value_dash)

        warmupValueText.text = getString(R.string.metrics_warmup_fmt, m.warmupCompleted, m.warmupTotal)
        samplesValueText.text = if (m.isComplete) {
            getString(R.string.metrics_samples_done_fmt, m.recordedSampleCount, m.targetSampleCount)
        } else {
            getString(R.string.metrics_samples_fmt, m.recordedSampleCount, m.targetSampleCount)
        }
        percentilesValueText.text = if (m.p50Ms != null && m.p95Ms != null && m.p99Ms != null) {
            String.format(Locale.US, getString(R.string.metrics_percentiles_fmt), m.p50Ms, m.p95Ms, m.p99Ms)
        } else {
            getString(R.string.value_dash)
        }
        resolutionValueText.text = m.resolutionLabel ?: getString(R.string.value_dash)
        errorsDropsValueText.text = getString(
            R.string.metrics_errors_drops_fmt,
            m.errorCount,
            m.observableDroppedCount,
        )
        totalAcceptedValueText.text = m.totalAccepted.toString()

        renderStartButton(state)
        renderModeButtons(state.isCapturing)
        autoCard.visibility = if (autoCaptureMode) View.VISIBLE else View.GONE

        val canStart = state.modelReady && !state.isCapturing && !state.permissionBlocked
        startButton.isEnabled = canStart
        startButton.alpha = if (canStart) 1.0f else 0.45f
        startButton.visibility = if (state.permissionBlocked) View.GONE else View.VISIBLE

        stopButton.isEnabled = state.isCapturing
        stopButton.alpha = if (state.isCapturing) 1.0f else 0.45f
        settingsButton.visibility = if (state.permissionBlocked) View.VISIBLE else View.GONE
    }

    private fun dp(value: Int): Int = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        value.toFloat(),
        resources.displayMetrics,
    ).toInt()

    companion object {
        private const val KEY_RESUME_AFTER_ROTATION = "vultus_resume_after_rotation"
        private const val KEY_AUTO_CAPTURE_MODE = "vultus_auto_capture_mode"
        private const val KEY_AUTO_INTERRUPTED_BY_ROTATION = "vultus_auto_interrupted_by_rotation"
        private const val AUTO_TICK_MS = 200L
        private val ACTIVE_AUTO_PHASES = setOf(
            AutoCapturePhase.SEARCHING,
            AutoCapturePhase.GUIDING,
            AutoCapturePhase.PROCESSING,
        )

        /** Demo-only limits; not product thresholds (T16). */
        private val AUTO_CAPTURE_CONFIG = AutoCaptureConfig(
            maxAttempts = 3,
            sessionTimeoutMs = 20_000L,
            minQualityScore = 0.30f,
        )
    }
}
