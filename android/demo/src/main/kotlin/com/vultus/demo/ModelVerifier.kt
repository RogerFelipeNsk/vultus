package com.vultus.demo

import com.vultus.sdk.VultusEngine
import com.vultus.sdk.VultusException
import java.io.File
import java.io.FileInputStream
import java.security.MessageDigest

/**
 * Approved BlazeFace model metadata matching `models/manifest.toml` (`green`, `Apache-2.0`).
 */
object BlazeFaceModelRegistry {
    const val FILE_NAME: String = "blaze_face_short_range.onnx"
    const val EXPECTED_SHA256_HEX: String =
        "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7"
    const val EXPECTED_SIZE_BYTES: Long = 425_659L
    const val MODEL_DISPLAY_NAME: String = "MediaPipe BlazeFace (Short-Range)"
    const val LICENSE_IDENTIFIER: String = "Apache-2.0"
}

/**
 * Safe, non-leaky model provisioning and verification failures (`AC1`).
 */
sealed class ModelProvisionError(override val message: String) : Exception(message) {
    class Missing(label: String) : ModelProvisionError(
        "Modelo BlazeFace ausente ($label). Execute `bash android/scripts/provision-model.sh` e recompile a demo antes de iniciar.",
    )

    class Unreadable(detail: String) : ModelProvisionError(
        "Não foi possível ler o arquivo do modelo BlazeFace: $detail",
    )

    class InvalidSize(expected: Long, actual: Long) : ModelProvisionError(
        "Tamanho inválido do modelo BlazeFace: esperado $expected B, obtido $actual B. Reprovisione o artefato.",
    )

    class InvalidSha256(expected: String, actual: String) : ModelProvisionError(
        "SHA-256 divergente para BlazeFace: esperado ${expected.take(12)}…, obtido ${actual.take(12)}…. Início bloqueado por integridade.",
    )

    class EngineInitFailed(detail: String) : ModelProvisionError(
        "Falha ao inicializar VultusEngine com BlazeFace: $detail",
    )
}

/**
 * Pure-JVM verifier checking file existence, exact byte size, and SHA-256 before loading
 * [VultusEngine.loadDetector] (`AC1`, `REQ-MOD-007`).
 */
object ModelVerifier {
    @Throws(ModelProvisionError::class)
    fun verifyFile(
        file: File,
        expectedSha256Hex: String = BlazeFaceModelRegistry.EXPECTED_SHA256_HEX,
        expectedSizeBytes: Long = BlazeFaceModelRegistry.EXPECTED_SIZE_BYTES,
    ) {
        if (!file.isFile) {
            throw ModelProvisionError.Missing(file.name)
        }
        val actualSize = file.length()
        if (actualSize != expectedSizeBytes) {
            throw ModelProvisionError.InvalidSize(expectedSizeBytes, actualSize)
        }

        val digest = try {
            val md = MessageDigest.getInstance("SHA-256")
            val buf = ByteArray(16 * 1024)
            FileInputStream(file).use { input ->
                while (true) {
                    val n = input.read(buf)
                    if (n <= 0) break
                    md.update(buf, 0, n)
                }
            }
            md.digest().joinToString("") { b -> "%02x".format(b) }
        } catch (e: Exception) {
            throw ModelProvisionError.Unreadable(e.message ?: "erro de leitura")
        }

        val normalizedExpected = expectedSha256Hex.trim().lowercase()
        if (digest != normalizedExpected) {
            throw ModelProvisionError.InvalidSha256(normalizedExpected, digest)
        }
    }

    @Throws(ModelProvisionError::class)
    fun loadValidatedDetector(
        file: File,
        expectedSha256Hex: String = BlazeFaceModelRegistry.EXPECTED_SHA256_HEX,
        expectedSizeBytes: Long = BlazeFaceModelRegistry.EXPECTED_SIZE_BYTES,
    ): VultusEngine {
        verifyFile(file, expectedSha256Hex, expectedSizeBytes)
        return try {
            VultusEngine.loadDetector(file.absolutePath, expectedSha256Hex)
        } catch (e: VultusException) {
            throw ModelProvisionError.EngineInitFailed(e.message)
        } catch (e: UnsatisfiedLinkError) {
            throw ModelProvisionError.EngineInitFailed("biblioteca nativa indisponível")
        }
    }
}
