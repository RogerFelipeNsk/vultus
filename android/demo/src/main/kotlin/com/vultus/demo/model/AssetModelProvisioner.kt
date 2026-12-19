package com.vultus.demo.model

import android.content.Context
import com.vultus.demo.BlazeFaceModelRegistry
import com.vultus.demo.ModelProvisionError
import com.vultus.demo.ModelVerifier
import com.vultus.sdk.VultusEngine
import java.io.File
import java.io.FileNotFoundException
import java.io.FileOutputStream
import java.security.MessageDigest

/**
 * Provisions the locally verified BlazeFace ONNX asset from APK `assets/` into app-private
 * `filesDir` after purging any previous copy, verifying byte length and SHA-256 before
 * initializing [VultusEngine.loadDetector] (`AC1`).
 */
object AssetModelProvisioner {
    private const val MODEL_SUBDIR = "vultus-models"

    @Throws(ModelProvisionError::class)
    fun provisionAndLoadDetector(context: Context): VultusEngine {
        val modelDir = File(context.filesDir, MODEL_SUBDIR)
        val destFile = File(modelDir, BlazeFaceModelRegistry.FILE_NAME)
        val tmpFile = File(modelDir, "${BlazeFaceModelRegistry.FILE_NAME}.tmp")

        // Never reuse a stale copy across builds or failed validations.
        if (destFile.exists()) {
            destFile.delete()
        }
        if (tmpFile.exists()) {
            tmpFile.delete()
        }

        if (!modelDir.exists() && !modelDir.mkdirs()) {
            throw ModelProvisionError.Unreadable("não foi possível preparar diretório local de modelos")
        }

        try {
            var totalBytes = 0L
            val md = MessageDigest.getInstance("SHA-256")
            val buf = ByteArray(16 * 1024)

            context.assets.open(BlazeFaceModelRegistry.FILE_NAME).use { input ->
                FileOutputStream(tmpFile).use { output ->
                    while (true) {
                        val read = input.read(buf)
                        if (read <= 0) break
                        md.update(buf, 0, read)
                        output.write(buf, 0, read)
                        totalBytes += read.toLong()
                    }
                    output.fd.sync()
                }
            }

            if (totalBytes != BlazeFaceModelRegistry.EXPECTED_SIZE_BYTES) {
                tmpFile.delete()
                throw ModelProvisionError.InvalidSize(
                    expected = BlazeFaceModelRegistry.EXPECTED_SIZE_BYTES,
                    actual = totalBytes,
                )
            }

            val digest = md.digest().joinToString("") { b -> "%02x".format(b) }
            val expected = BlazeFaceModelRegistry.EXPECTED_SHA256_HEX.lowercase()
            if (digest != expected) {
                tmpFile.delete()
                throw ModelProvisionError.InvalidSha256(expected = expected, actual = digest)
            }

            if (!tmpFile.renameTo(destFile)) {
                tmpFile.delete()
                throw ModelProvisionError.Unreadable("falha ao mover modelo verificado")
            }
        } catch (_: FileNotFoundException) {
            tmpFile.delete()
            throw ModelProvisionError.Missing(BlazeFaceModelRegistry.FILE_NAME)
        } catch (e: ModelProvisionError) {
            tmpFile.delete()
            destFile.delete()
            throw e
        } catch (e: Exception) {
            tmpFile.delete()
            destFile.delete()
            throw ModelProvisionError.Unreadable(e.message ?: "erro ao extrair ativo")
        }

        return try {
            ModelVerifier.loadValidatedDetector(destFile)
        } catch (e: ModelProvisionError) {
            destFile.delete()
            throw e
        }
    }
}
