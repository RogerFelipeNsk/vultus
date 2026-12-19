package com.vultus.demo

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionMetricsCollectorTest {
    @Test
    fun `discards 30 warmup frames, computes nearest-rank 150 285 297 for 1 to 300 ms, and resets cleanly`() {
        val collector = SessionMetricsCollector()
        var nowNs = 1_000_000_000L

        // 30 warmup successes (should not enter the 300-sample percentile series)
        for (i in 1..30) {
            nowNs += 33_000_000L
            collector.recordSuccess(
                durationNs = 999_000_000L, // intentionally extreme to prove warmup exclusion
                timestampNowNs = nowNs,
                uprightWidth = 480,
                uprightHeight = 640,
            )
        }
        val afterWarmup = collector.snapshot()
        assertEquals(30, afterWarmup.warmupCompleted)
        assertEquals(0, afterWarmup.recordedSampleCount)
        assertFalse(afterWarmup.isComplete)
        assertNull(afterWarmup.p50Ms)

        // Interleave errors and observable busy drops; neither may enter percentile series.
        collector.recordError()
        collector.recordError()
        collector.recordObservableDrop()
        collector.recordObservableDrop()
        collector.recordObservableDrop()

        // 300 measured samples: 1..300 ms in reverse order to prove sorting.
        for (ms in 300 downTo 1) {
            nowNs += 33_333_333L
            collector.recordSuccess(
                durationNs = ms.toLong() * 1_000_000L,
                timestampNowNs = nowNs,
                uprightWidth = 480,
                uprightHeight = 640,
            )
        }

        // Extra samples after 300 must not alter the 300-sample percentile series.
        nowNs += 33_333_333L
        collector.recordSuccess(
            durationNs = 500_000_000L,
            timestampNowNs = nowNs,
            uprightWidth = 480,
            uprightHeight = 640,
        )

        val snap = collector.snapshot()
        assertEquals(30, snap.warmupCompleted)
        assertEquals(300, snap.recordedSampleCount)
        assertTrue(snap.isComplete)
        assertEquals(331L, snap.totalAccepted)
        assertEquals(2L, snap.errorCount)
        assertEquals(3L, snap.observableDroppedCount)
        assertEquals("480x640", snap.resolutionLabel)
        assertEquals(150.0, snap.p50Ms!!, 1e-6)
        assertEquals(285.0, snap.p95Ms!!, 1e-6)
        assertEquals(297.0, snap.p99Ms!!, 1e-6)
        assertNotNull(snap.processedFps)
        assertEquals(30.0, snap.processedFps!!, 0.2)

        // Reset clears everything cleanly.
        collector.reset()
        val resetSnap = collector.snapshot()
        assertEquals(0, resetSnap.warmupCompleted)
        assertEquals(0, resetSnap.recordedSampleCount)
        assertFalse(resetSnap.isComplete)
        assertEquals(0L, resetSnap.totalAccepted)
        assertEquals(0L, resetSnap.errorCount)
        assertEquals(0L, resetSnap.observableDroppedCount)
        assertNull(resetSnap.lastLatencyMs)
        assertNull(resetSnap.p50Ms)
        assertNull(resetSnap.p95Ms)
        assertNull(resetSnap.p99Ms)
        assertNull(resetSnap.processedFps)
        assertNull(resetSnap.resolutionLabel)
    }
}
