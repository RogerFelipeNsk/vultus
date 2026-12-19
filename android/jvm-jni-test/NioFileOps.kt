import com.vultus.sdk.storage.VaultFileOps
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Host-test file primitives. [failMidWrite] makes the next [write] persist only half of the bytes
 * and then fail, imitating an interrupted write. Not packaged.
 */
class NioFileOps : VaultFileOps {
    val failMidWrite = AtomicBoolean(false)

    override fun write(file: File, bytes: ByteArray) {
        if (failMidWrite.compareAndSet(true, false)) {
            FileOutputStream(file).use { it.write(bytes, 0, bytes.size / 2) }
            throw IOException()
        }
        super.write(file, bytes)
    }

    override fun syncDirectory(dir: File) {}
}
