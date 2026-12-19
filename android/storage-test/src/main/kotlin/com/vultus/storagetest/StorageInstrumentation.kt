package com.vultus.storagetest

import android.app.Activity
import android.app.Instrumentation
import android.content.Context
import android.os.Bundle
import android.security.keystore.KeyInfo
import com.vultus.sdk.storage.AndroidKeyStoreProvider
import com.vultus.sdk.storage.AndroidTemplateVault
import com.vultus.sdk.storage.AndroidTemplateVaults
import com.vultus.sdk.storage.KeyProvider
import com.vultus.sdk.storage.KeyPurpose
import com.vultus.sdk.storage.KeyUnavailableException
import java.io.File
import java.security.KeyStore
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory

/**
 * Instrumentation of the isolated package `com.vultus.storagetest` for the T18 proofs against the
 * **real AndroidKeyStore**. Phases are run in separate processes by `run-avd.sh`:
 *
 * * `1`: A/B isolation, batches of 1 and 8, duplicates, concurrency, failures, tampering, key
 *   loss (in a second, throw-away scope), Rust consumer. Leaves A and B persisted.
 * * `2`: new process; reads A/B, verifies, deletes A.
 * * `3`: new process; A absent, B present; deletes B.
 * * `cleanup`: removes only the keys and files of this test's scopes and checks that nothing is left.
 *
 * Outputs contain only phase names, numeric counts and fixed messages: no identifiers or data.
 */
class StorageInstrumentation : Instrumentation() {
    private lateinit var args: Bundle

    override fun onCreate(arguments: Bundle?) {
        super.onCreate(arguments)
        args = arguments ?: Bundle()
        start()
    }

    override fun onStart() {
        val out = Bundle()
        var code = Activity.RESULT_OK
        try {
            val scope = args.getString("scope") ?: throw Fail("scope ausente")
            require(scope.startsWith("vultus-t18-test-")) { "scope fora do padrão de teste" }
            val ctx = targetContext
            when (val phase = args.getString("phase")) {
                "1" -> phase1(ctx, scope, out)
                "2" -> phase2(ctx, scope, out)
                "3" -> phase3(ctx, scope, out)
                "cleanup" -> cleanup(ctx, scope, out)
                "probe" -> probe(ctx, out)
                else -> throw Fail("fase desconhecida")
            }
            out.putString("result", "PASS")
        } catch (e: Fail) {
            code = Activity.RESULT_CANCELED
            out.putString("result", "FAIL: ${e.message}")
        } catch (t: Throwable) {
            code = Activity.RESULT_CANCELED
            out.putString("result", "FAIL: ${t.javaClass.simpleName}")
        }
        finish(code, out)
    }

    private class Fail(msg: String) : Exception(msg)

    private var checks = 0

    private fun check(cond: Boolean, msg: String) {
        checks++
        if (!cond) throw Fail(msg)
    }

    private fun eq(actual: Any?, expected: Any?, msg: String) = check(actual == expected, "$msg (obtido=$actual esperado=$expected)")

    private fun LongArray.storage() = this[0]

    /** Fault-injecting wrapper around the real provider; real key operations otherwise. */
    private class Faulty(private val real: KeyProvider) : KeyProvider by real {
        @Volatile var failSeal = false
        override fun seal(aad: ByteArray, plaintext: ByteArray): ByteArray {
            if (failSeal) throw KeyUnavailableException()
            return real.seal(aad, plaintext)
        }
    }

    private fun recordFiles(v: AndroidTemplateVault): List<File> =
        v.storageDirectory().listFiles()!!.filter { it.isFile && it.name != ".lock" && !it.name.startsWith("tmp-") }

    private fun scanDataDir(ctx: Context, forbidden: List<String>) {
        val roots = listOfNotNull(ctx.filesDir.parentFile)
        for (r in roots) r.walkTopDown().filter { it.isFile }.forEach { f ->
            if (f.name == "expected.txt") return@forEach
            val text = String(f.readBytes(), Charsets.ISO_8859_1)
            for (bad in forbidden) check(!text.contains(bad), "conteúdo proibido em arquivo do app")
            check(forbidden.none { f.name.contains(it) }, "nome de arquivo contém identificador")
        }
    }

    private fun phase1(ctx: Context, scope: String, out: Bundle) {
        val faulty = arrayOfNulls<Faulty>(1)
        val vault = AndroidTemplateVaults.open(ctx, scope) { Faulty(it).also { f -> faulty[0] = f } }
        val h = vault.registerNative()
        check(h > 0, "registro nativo")
        check(AndroidTemplateVaults.keysPresent(scope) == (false to false), "cofre novo sem chaves antes do primeiro cadastro")
        eq(Harness.nativeRead(h, "subject-a").storage(), 2L, "cofre novo: NotFound")
        check(AndroidTemplateVaults.keysPresent(scope) == (false to false), "leitura não cria chaves")

        eq(Harness.nativeCreate(h, "subject-a", 1, 1).toList(), listOf(0L, 0L, 1L), "cria A (1)")
        check(AndroidTemplateVaults.keysPresent(scope) == (true to true), "duas chaves provisionadas no AndroidKeyStore")
        val fileA = recordFiles(vault).single()
        eq(Harness.nativeCreate(h, "subject-b", 2, 8).toList(), listOf(0L, 0L, 8L), "cria B (8)")
        val names = recordFiles(vault).map { it.name }.toSet()
        check(names.size == 2 && names.contains(fileA.name), "dois arquivos")
        check(names.all { it.length == 64 && it.all { c -> c in '0'..'9' || c in 'a'..'f' } }, "nomes HMAC hexadecimais")
        val fileB = recordFiles(vault).first { it.name != fileA.name }
        val ra = Harness.nativeRead(h, "subject-a")
        val rb = Harness.nativeRead(h, "subject-b")
        eq(ra.slice(0..3), listOf(0L, 0L, 1L, 2L), "A lido"); eq(rb.slice(0..3), listOf(0L, 0L, 8L, 2L), "B lido")
        check(ra[4] != rb[4], "A e B distintos")
        eq(Harness.nativeCreate(h, "subject-a", 3, 2).storage(), 1L, "duplicidade")
        eq(Harness.nativeRead(h, "subject-a").toList(), ra.toList(), "duplicidade não altera A")
        eq(Harness.nativeRead(h, "subject-none").storage(), 2L, "ausente")

        // Concurrency: 16 threads, and two vault instances.
        val vault2 = AndroidTemplateVaults.open(ctx, scope)
        val h2 = vault2.registerNative()
        val r = Harness.nativeConcurrentCreate(h, "subject-c", 16, 3)
        eq(listOf(r[2], r[3], r[4]), listOf(1L, 15L, 0L), "16 threads: 1 vencedor")
        val pool = Executors.newFixedThreadPool(2)
        val rs = try {
            listOf(h, h2).map { x -> pool.submit<LongArray> { Harness.nativeConcurrentCreate(x, "subject-d", 8, 2) } }
                .map { it.get(120, TimeUnit.SECONDS) }
        } finally {
            pool.shutdownNow()
        }
        eq(rs.sumOf { it[2] }, 1L, "duas instâncias: 1 vencedor"); eq(rs.sumOf { it[4] }, 0L, "sem erros")
        eq(Harness.nativeDelete(h, "subject-c").toList(), listOf(0L, 0L, 3L), "limpa C")
        eq(Harness.nativeDelete(h2, "subject-d").toList(), listOf(0L, 0L, 2L), "limpa D")

        // Concurrent create/delete/recovery without deadlock. Every worker future is awaited under
        // a global deadline, worker exceptions fail the proof, every operation is counted and the
        // executor is always shut down.
        val workers = 8
        val rounds = 15
        val bad = java.util.concurrent.atomic.AtomicInteger()
        val inject = args.getString("inject_worker_failure") == "true"
        val ex = Executors.newFixedThreadPool(workers)
        try {
            val futures = (0 until workers).map { i ->
                ex.submit<Int> {
                    var ops = 0
                    repeat(rounds) { n ->
                        if (inject && i == 3 && n == 7) throw IllegalStateException("falha simulada de worker")
                        val ok = when (i % 4) {
                            0, 1 -> Harness.nativeCreate(h, "subject-e", i, 1 + n % 3).storage().let { it == 0L || it == 1L }
                            2 -> Harness.nativeDelete(h, "subject-e").let {
                                // DeleteFailed is allowed only as CHANGED (the request stopped on purpose).
                                it[0] == 0L || it[0] == 2L || (it[0] == 6L && it[1] == 3L)
                            }
                            else -> { AndroidTemplateVaults.open(ctx, scope); true }
                        }
                        if (!ok) bad.incrementAndGet()
                        ops++
                    }
                    ops
                }
            }
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(180)
            var completed = 0
            for (f in futures) {
                try {
                    completed += f.get(maxOf(1L, deadline - System.nanoTime()), TimeUnit.NANOSECONDS)
                } catch (e: java.util.concurrent.ExecutionException) {
                    throw Fail("worker falhou: " + (e.cause?.javaClass?.simpleName ?: "?"))
                } catch (e: java.util.concurrent.TimeoutException) {
                    throw Fail("sem deadlock: tempo esgotado")
                }
            }
            eq(completed, workers * rounds, "todas as operações concorrentes contabilizadas")
            eq(bad.get(), 0, "resultados consistentes sob concorrência")
        } finally {
            ex.shutdownNow()
        }
        Harness.nativeDelete(h, "subject-e")

        // Partial failure: nothing written, nothing overwritten.
        val before = recordFiles(vault).map { it.name }.sorted()
        faulty[0]!!.failSeal = true
        eq(Harness.nativeCreate(h, "subject-f", 5, 3).toList(), listOf(5L, 5L, 0L), "falha de chave: WriteFailed")
        eq(Harness.nativeCreate(h, "subject-a", 9, 8).storage(), 5L, "falha sobre A existente")
        faulty[0]!!.failSeal = false
        eq(Harness.nativeRead(h, "subject-a").toList(), ra.toList(), "A intacto")
        eq(recordFiles(vault).map { it.name }.sorted(), before, "sem arquivo parcial")
        check(vault.storageDirectory().listFiles()!!.none { it.name.startsWith("tmp-") }, "sem temporário")

        // Tampering with the real AES-GCM (AAD enforced by the platform provider).
        val original = fileA.readBytes()
        fun flip(i: Int) = original.copyOf().also { it[i] = (it[i].toInt() xor 1).toByte() }
        for (idx in listOf(original.size - 1, original.size - 20, 15)) {
            fileA.writeBytes(flip(idx))
            eq(Harness.nativeRead(h, "subject-a").storage(), 3L, "adulteração byte $idx")
        }
        fileA.writeBytes(flip(original.size - 1))
        eq(Harness.nativeDelete(h, "subject-a").slice(0..1), listOf(6L, 6L), "exclusão recusa registro inautêntico")
        check(fileA.exists(), "registro adulterado não removido")
        fileA.writeBytes(original.copyOf().also { it[5] = 9 })
        eq(Harness.nativeRead(h, "subject-a").slice(0..1), listOf(3L, 7L), "versão desconhecida")
        fileA.writeBytes(original.copyOfRange(0, original.size / 2))
        eq(Harness.nativeRead(h, "subject-a").storage(), 3L, "registro incompleto")
        fileA.writeBytes(ByteArray(546 + 8 * (4 + 15 + 255 + 255 + 16384) + 17))
        eq(Harness.nativeRead(h, "subject-a").slice(0..1), listOf(3L, 8L), "tamanho excessivo")
        fileA.writeBytes(original)
        fileB.writeBytes(original) // A's record under B's name: context mismatch
        eq(Harness.nativeRead(h, "subject-b").slice(0..1), listOf(3L, 6L), "contexto divergente (B com registro de A)")
        eq(Harness.nativeRead(h, "subject-a").toList(), ra.toList(), "A restaurado")
        fileB.writeBytes(File(vault.storageDirectory(), fileB.name).readBytes().let { original }) // keep B tampered-copy for delete below
        // Restore B by recreating it.
        check(fileB.delete(), "remove cópia indevida de B")
        eq(Harness.nativeCreate(h, "subject-b", 2, 8).storage(), 0L, "B recriado")
        val rb2 = Harness.nativeRead(h, "subject-b")
        eq(rb2.toList(), rb.toList(), "B recriado idêntico (determinístico)")

        // Rust consumer on the real vault.
        eq(Harness.nativeServiceEnroll(h, "subject-svc", 100)[0], 0L, "consumidor Rust cadastra")
        val ok = Harness.nativeServiceVerify(h, "subject-svc", 104)
        eq(ok.toList().take(4), listOf(0L, 0L, 0L, 1L), "genuíno: Match, sem aprovação, OfflineUnattested")
        val cross = Harness.nativeServiceVerify(h, "subject-svc", 207)
        eq(cross[1], 2L, "outra pessoa NonMatch"); eq(cross[2], 0L, "sem aprovação")
        eq(Harness.nativeDelete(h, "subject-svc").storage(), 0L, "limpa serviço")

        // Key loss in a throw-away scope: detected, nothing recreated, nothing removed.
        val lossScope = "$scope-keyloss"
        val lv = AndroidTemplateVaults.open(ctx, lossScope)
        val lh = lv.registerNative()
        eq(Harness.nativeCreate(lh, "subject-a", 1, 1).storage(), 0L, "escopo de perda: cria")
        val lossFiles = recordFiles(lv).associate { it.name to it.readBytes().toList() }
        KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            .deleteEntry("vultus.tpl.index.v1." + AndroidTemplateVaults.scopeTag(lossScope))
        eq(AndroidTemplateVaults.keysPresent(lossScope), true to false, "só a chave de índice foi removida")
        eq(Harness.nativeRead(lh, "subject-a").slice(0..1), listOf(4L, 4L), "chave de índice perdida: KEY_LOST")
        eq(Harness.nativeRead(lh, "subject-ausente").slice(0..1), listOf(4L, 4L), "ausência não vira cofre vazio")
        eq(Harness.nativeCreate(lh, "subject-z", 2, 1).slice(0..1), listOf(5L, 4L), "cadastro interrompido")
        eq(Harness.nativeDelete(lh, "subject-a").slice(0..1), listOf(6L, 4L), "exclusão interrompida")
        eq(AndroidTemplateVaults.keysPresent(lossScope), true to false, "chave de índice não foi recriada")
        eq(recordFiles(lv).associate { it.name to it.readBytes().toList() }, lossFiles, "registros preservados")
        val lv2 = AndroidTemplateVaults.open(ctx, lossScope) // reopening detects the same
        val lh2 = lv2.registerNative()
        eq(Harness.nativeRead(lh2, "subject-a").slice(0..1), listOf(4L, 4L), "reabertura detecta perda")
        lv.releaseNative(lh); lv2.releaseNative(lh2)

        // Clean slate for the persistence phases: only A and B remain in the main scope.
        eq(Harness.nativeDelete(h, "subject-f").storage(), 2L, "F nunca existiu")
        eq(recordFiles(vault).map { it.name }.sorted(), listOf(fileA.name, fileB.name).sorted(), "A e B persistidos")
        scanDataDir(ctx, listOf("subject-a", "subject-b", "VLTT"))

        // Info only (no assertion): where the keys live on this AVD.
        val sk = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            .getKey("vultus.tpl.data.v1." + AndroidTemplateVaults.scopeTag(scope), null) as SecretKey
        val info = SecretKeyFactory.getInstance(sk.algorithm, "AndroidKeyStore").getKeySpec(sk, KeyInfo::class.java) as KeyInfo
        out.putString("key_inside_secure_hardware", info.isInsideSecureHardware.toString())

        File(ctx.filesDir, "expected.txt").writeText(
            listOf(ra[4], rb[4], fileA.name, fileB.name).joinToString("\n"),
        )
        out.putInt("checks", checks)
        vault2.releaseNative(h2); vault.releaseNative(h)
    }

    private fun expected(ctx: Context): List<String> = File(ctx.filesDir, "expected.txt").readText().split("\n")

    private fun phase2(ctx: Context, scope: String, out: Bundle) {
        val (fa, fb, nameA, nameB) = expected(ctx).let { listOf(it[0].toLong(), it[1].toLong(), it[2], it[3]) }
        val vault = AndroidTemplateVaults.open(ctx, scope)
        val h = vault.registerNative()
        eq(recordFiles(vault).map { it.name }.sorted(), listOf(nameA as String, nameB as String).sorted(), "mesmos arquivos após término do processo")
        val ra = Harness.nativeRead(h, "subject-a"); val rb = Harness.nativeRead(h, "subject-b")
        eq(ra.slice(0..3), listOf(0L, 0L, 1L, 2L), "A após reinício"); eq(rb.slice(0..3), listOf(0L, 0L, 8L, 2L), "B após reinício")
        eq(ra[4], fa, "conteúdo de A idêntico após reinício"); eq(rb[4], fb, "conteúdo de B idêntico após reinício")
        eq(Harness.nativeCreate(h, "subject-a", 3, 1).storage(), 1L, "duplicidade após reinício")
        eq(Harness.nativeDelete(h, "subject-a").toList(), listOf(0L, 0L, 1L), "exclui A")
        eq(Harness.nativeRead(h, "subject-a").storage(), 2L, "A ausente")
        eq(Harness.nativeRead(h, "subject-b").toList(), rb.toList(), "B preservado")
        eq(recordFiles(vault).map { it.name }, listOf(nameB), "só B resta")
        out.putInt("checks", checks)
        vault.releaseNative(h)
    }

    private fun phase3(ctx: Context, scope: String, out: Bundle) {
        val e = expected(ctx)
        val vault = AndroidTemplateVaults.open(ctx, scope)
        val h = vault.registerNative()
        eq(Harness.nativeRead(h, "subject-a").storage(), 2L, "A continua ausente após novo reinício")
        val rb = Harness.nativeRead(h, "subject-b")
        eq(rb.slice(0..3), listOf(0L, 0L, 8L, 2L), "B continua presente")
        eq(rb[4], e[1].toLong(), "conteúdo de B idêntico")
        scanDataDir(ctx, listOf("subject-a", "subject-b", "VLTT"))
        out.putInt("checks", checks)
        vault.releaseNative(h)
    }

    /** Diagnostic: errno of `Os.link`/`Os.rename` inside the app's noBackupFilesDir (no data). */
    private fun probe(ctx: Context, out: Bundle) {
        val d = File(ctx.noBackupFilesDir, "probe-" + System.nanoTime()).also { it.mkdirs() }
        try {
            val a = File(d, "a"); a.writeBytes(byteArrayOf(1))
            val b = File(d, "b")
            try { android.system.Os.link(a.path, b.path); out.putString("link", "ok") }
            catch (e: android.system.ErrnoException) { out.putString("link", "errno=" + e.errno + " " + android.system.OsConstants.errnoName(e.errno)) }
            try { android.system.Os.symlink(a.path, File(d, "c").path); out.putString("symlink", "ok") }
            catch (e: android.system.ErrnoException) { out.putString("symlink", "errno=" + e.errno) }
            out.putString("dir", d.parentFile!!.path.replace(ctx.packageName, "PKG"))
        } finally { d.deleteRecursively() }
    }

    private fun cleanup(ctx: Context, scope: String, out: Bundle) {
        for (s in listOf(scope, "$scope-keyloss")) {
            val dir = File(File(ctx.noBackupFilesDir, "vultus-templates"), AndroidTemplateVaults.scopeTag(s))
            dir.deleteRecursively()
            AndroidTemplateVaults.destroyScopeKeys(s)
            eq(AndroidTemplateVaults.keysPresent(s), false to false, "chaves removidas")
            check(!dir.exists(), "diretório removido")
        }
        File(ctx.filesDir, "expected.txt").delete()
        out.putString("cleanup", "done")
    }
}
