package com.vultus.demo

/**
 * Immutable snapshot of per-session real-inference metrics (`AC4`).
 */
data class SessionMetricsSummary(
    val warmupTotal: Int = SessionMetricsCollector.DEFAULT_WARMUP_COUNT,
    val warmupCompleted: Int = 0,
    val targetSampleCount: Int = SessionMetricsCollector.DEFAULT_TARGET_SAMPLE_COUNT,
    val recordedSampleCount: Int = 0,
    val isComplete: Boolean = false,
    val totalAccepted: Long = 0L,
    val errorCount: Long = 0L,
    val observableDroppedCount: Long = 0L,
    val lastLatencyMs: Double? = null,
    val p50Ms: Double? = null,
    val p95Ms: Double? = null,
    val p99Ms: Double? = null,
    val processedFps: Double? = null,
    val resolutionLabel: String? = null,
)

/**
 * Pure-JVM per-session metrics collector for real BlazeFace inference (`AC4`):
 * - Discards the first [warmupCount] (30) successful analyses.
 * - Measures the next [targetSampleCount] (300) monotonic `System.nanoTime()` SDK durations.
 * - Counts errors and **only observable** busy drops (`IgnoredBusy`) outside the 300-sample series.
 * - Computes nearest-rank `p50`/`p95`/`p99` in milliseconds (`1..300 ms` -> `150/285/297 ms`).
 */
class SessionMetricsCollector(
    private val warmupCount: Int = DEFAULT_WARMUP_COUNT,
    private val targetSampleCount: Int = DEFAULT_TARGET_SAMPLE_COUNT,
) {
    private val samplesMs = ArrayList<Double>(targetSampleCount.coerceAtLeast(1))
    private val recentSuccessTimestampsNs = ArrayDeque<Long>(FPS_WINDOW_SIZE)

    private var totalAccepted: Long = 0L
    private var errorCount: Long = 0L
    private var observableDroppedCount: Long = 0L
    private var lastLatencyMs: Double? = null
    private var resolutionLabel: String? = null

    fun reset() {
        totalAccepted = 0L
        errorCount = 0L
        observableDroppedCount = 0L
        samplesMs.clear()
        lastLatencyMs = null
        resolutionLabel = null
        recentSuccessTimestampsNs.clear()
    }

    fun recordSuccess(
        durationNs: Long,
        timestampNowNs: Long,
        uprightWidth: Int,
        uprightHeight: Int,
    ) {
        val clampedNs = durationNs.coerceAtLeast(0L)
        val durationMs = clampedNs / 1_000_000.0
        totalAccepted += 1L
        lastLatencyMs = durationMs
        resolutionLabel = "${uprightWidth}x${uprightHeight}"

        if (recentSuccessTimestampsNs.size >= FPS_WINDOW_SIZE) {
            recentSuccessTimestampsNs.removeFirst()
        }
        recentSuccessTimestampsNs.addLast(timestampNowNs)

        if (totalAccepted > warmupCount.toLong() && samplesMs.size < targetSampleCount) {
            samplesMs.add(durationMs)
        }
    }

    fun recordError() {
        errorCount += 1L
    }

    /**
     * Records an observable busy-slot drop (`FrameExecutionOutcome.IgnoredBusy`).
     * Internal CameraX `KEEP_ONLY_LATEST` drops inside the producer queue are not directly observable
     * and are intentionally not guessed or fabricated.
     */
    fun recordObservableDrop() {
        observableDroppedCount += 1L
    }

    fun snapshot(): SessionMetricsSummary {
        val sorted = samplesMs.sorted()
        val p50 = nearestRankPercentile(sorted, 50)
        val p95 = nearestRankPercentile(sorted, 95)
        val p99 = nearestRankPercentile(sorted, 99)

        val fps = if (recentSuccessTimestampsNs.size >= 2) {
            val first = recentSuccessTimestampsNs.first()
            val last = recentSuccessTimestampsNs.last()
            if (last > first) {
                val elapsedSec = (last - first) / 1_000_000_000.0
                if (elapsedSec > 0.0) (recentSuccessTimestampsNs.size - 1) / elapsedSec else null
            } else {
                null
            }
        } else {
            null
        }

        return SessionMetricsSummary(
            warmupTotal = warmupCount,
            warmupCompleted = totalAccepted.coerceAtMost(warmupCount.toLong()).toInt(),
            targetSampleCount = targetSampleCount,
            recordedSampleCount = samplesMs.size,
            isComplete = samplesMs.size >= targetSampleCount,
            totalAccepted = totalAccepted,
            errorCount = errorCount,
            observableDroppedCount = observableDroppedCount,
            lastLatencyMs = lastLatencyMs,
            p50Ms = p50,
            p95Ms = p95,
            p99Ms = p99,
            processedFps = fps,
            resolutionLabel = resolutionLabel,
        )
    }

    companion object {
        const val DEFAULT_WARMUP_COUNT: Int = 30
        const val DEFAULT_TARGET_SAMPLE_COUNT: Int = 300
        private const val FPS_WINDOW_SIZE: Int = 30

        /**
         * Nearest-rank percentile (`rank = ceil(P / 100 * N)` in 1-based indexing).
         */
        fun nearestRankPercentile(sortedValues: List<Double>, percentile: Int): Double? {
            if (sortedValues.isEmpty() || percentile !in 1..100) {
                return null
            }
            val n = sortedValues.size
            val rank = (percentile * n + 99) / 100
            val index = (rank - 1).coerceIn(0, n - 1)
            return sortedValues[index]
        }
    }
}
