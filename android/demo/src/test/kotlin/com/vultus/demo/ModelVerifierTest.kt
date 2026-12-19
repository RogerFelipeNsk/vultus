package com.vultus.demo

import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.security.MessageDigest

class ModelVerifierTest {
    @Test
    fun `rejects missing, wrong size, and tampered sha256 while accepting valid digest`() {
        val dir = Files.createTempDirectory("vultus-model-verifier-test").toFile()
        try {
            val missing = File(dir, "missing.onnx")
            val missingErr = assertThrows(ModelProvisionError.Missing::class.java) {
                ModelVerifier.verifyFile(missing)
            }
            assertTrue(missingErr.message.contains("missing.onnx"))

            val wrongSize = File(dir, "short.onnx").apply { writeBytes(byteArrayOf(1, 2, 3)) }
            assertThrows(ModelProvisionError.InvalidSize::class.java) {
                ModelVerifier.verifyFile(wrongSize)
            }

            val payload = ByteArray(BlazeFaceModelRegistry.EXPECTED_SIZE_BYTES.toInt()) { idx ->
                (idx and 0xFF).toByte()
            }
            val sha = MessageDigest.getInstance("SHA-256")
                .digest(payload)
                .joinToString("") { "%02x".format(it) }

            val validFile = File(dir, "valid.onnx").apply { writeBytes(payload) }
            ModelVerifier.verifyFile(validFile, expectedSha256Hex = sha)

            payload[0] = (payload[0].toInt() xor 0xFF).toByte()
            val tampered = File(dir, "tampered.onnx").apply { writeBytes(payload) }
            assertThrows(ModelProvisionError.InvalidSha256::class.java) {
                ModelVerifier.verifyFile(tampered, expectedSha256Hex = sha)
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}
