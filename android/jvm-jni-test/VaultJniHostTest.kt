import com.vultus.sdk.storage.AndroidTemplateVault
import com.vultus.sdk.storage.KeyPurpose
import com.vultus.storagetest.Harness
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.PrintStream
import java.nio.file.Files
import java.security.MessageDigest
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import javax.crypto.Mac

/**
 * Host JVM/JNI proof of the persistent template repository: the real `libvultus_ffi` built with the
 * `android-storage-harness` feature (Rust consumer), the real Kotlin vault classes from the AAR,
 * and a JCE key provider standing in for AndroidKeyStore. Synthetic data only.
 */
private const val SENTINEL = "sentinel-subj-h7q2"
private const val SENSITIVE = "SENSITIVE_TEST_789"
private const val MAX_ENVELOPE = 546 + 8 * (4 + 15 + 255 + 255 + 16384) + 16

private var checks = 0

private fun check(cond: Boolean, msg: String) {
    checks++
    if (!cond) throw AssertionError("FALHOU: $msg")
}

private fun eq(actual: Any?, expected: Any?, msg: String) = check(actual == expected, "$msg (obtido=$actual esperado=$expected)")

private fun LongArray.storage() = this[0]
private fun LongArray.vault() = this[1]

private class Rig(val root: File, val scope: String, val model: KeyModel) {
    val ops = NioFileOps()
    val vaults = ArrayList<AndroidTemplateVault>()
    val handles = ArrayList<Long>()

    fun open(): Pair<AndroidTemplateVault, Long> {
        val v = AndroidTemplateVault(root, scope, JceKeyProvider(model), ops)
        val h = v.registerNative()
        check(h > 0, "registro nativo devolve handle positivo")
        vaults += v
        handles += h
        return v to h
    }

    fun close() {
        vaults.zip(handles).forEach { (v, h) -> v.releaseNative(h) }
    }
}

private fun newRig(): Rig {
    val root = Files.createTempDirectory("vultus-t18-host").toFile()
    return Rig(root, "t18-host-" + System.nanoTime(), KeyModel())
}

private fun recordFiles(v: AndroidTemplateVault): List<File> =
    v.storageDirectory().listFiles()!!.filter { it.isFile && it.name != ".lock" && !it.name.startsWith("tmp-") }

/** Independent reference of the file naming: HMAC(index key, lp(domain)‖lp(sha256(scope))‖lp(subject)). */
private fun expectedName(rig: Rig, subject: String): String {
    fun lp(b: ByteArray) = byteArrayOf((b.size ushr 24).toByte(), (b.size ushr 16).toByte(), (b.size ushr 8).toByte(), b.size.toByte()) + b
    val scopeDigest = MessageDigest.getInstance("SHA-256").digest(rig.scope.toByteArray())
    val input = lp("vultus.tpl.file.v1".toByteArray()) + lp(scopeDigest) + lp(subject.toByteArray())
    val mac = Mac.getInstance("HmacSHA256")
    mac.init(rig.model.keys[KeyPurpose.INDEX]!!)
    return mac.doFinal(input).joinToString("") { "%02x".format(it) }
}

private fun contractAndRestart() {
    val rig = newRig()
    val (v1, h1) = rig.open()
    val a = "subject-a"
    val b = "subject-b"

    eq(Harness.nativeCreate(h1, a, 1, 1).toList(), listOf(0L, 0L, 1L), "cria A (lote 1)")
    eq(Harness.nativeCreate(h1, b, 2, 8).toList(), listOf(0L, 0L, 8L), "cria B (lote 8)")
    val ra = Harness.nativeRead(h1, a)
    val rb = Harness.nativeRead(h1, b)
    eq(ra.slice(0..3), listOf(0L, 0L, 1L, 2L), "A lido (1 template, dim 2)")
    eq(rb.slice(0..3), listOf(0L, 0L, 8L, 2L), "B lido (8 templates, dim 2)")
    check(ra[4] != rb[4], "A e B têm conteúdo diferente (impressão digital)")

    eq(Harness.nativeCreate(h1, a, 3, 2).storage(), 1L, "duplicidade devolve AlreadyExists")
    eq(Harness.nativeRead(h1, a).toList(), ra.toList(), "duplicidade não altera A")
    eq(Harness.nativeRead(h1, "subject-none").storage(), 2L, "ausente: NotFound")
    eq(Harness.nativeCreate(h1, "bad id", 1, 1).storage(), 20L, "id inválido não chega ao cofre") // FAIL_HANDLE class: subject invalid

    // Names are HMACs of the subject: independent reference, nothing in clear.
    val names = recordFiles(v1).map { it.name }.toSet()
    eq(names, setOf(expectedName(rig, a), expectedName(rig, b)), "nomes de arquivo = HMAC independente")
    check(names.all { it.length == 64 && it.all { c -> c in '0'..'9' || c in 'a'..'f' } }, "nomes hexadecimais de 64 chars")
    val bytesA = File(v1.storageDirectory(), expectedName(rig, a)).readBytes()
    check(String(bytesA, Charsets.ISO_8859_1).startsWith("VLTE"), "envelope começa com magic VLTE")
    check(!String(bytesA, Charsets.ISO_8859_1).contains("VLTT"), "template em claro não é gravado")
    check(!String(bytesA, Charsets.ISO_8859_1).contains(a), "identidade não é gravada")
    check(bytesA.size <= MAX_ENVELOPE, "tamanho dentro do limite")
    check(rig.root.walkTopDown().none { it.name.contains(a) || it.name.contains(b) }, "nenhum nome de arquivo ou pasta contém o sujeito")

    // Reopen: a second vault instance (new Kotlin objects, same store) keeps the data.
    val (v2, h2) = rig.open()
    eq(Harness.nativeRead(h2, a).toList(), ra.toList(), "reabertura mantém A")
    eq(Harness.nativeRead(h2, b).toList(), rb.toList(), "reabertura mantém B")

    // Delete A through instance 2; instance 1 must see it gone and B preserved.
    eq(Harness.nativeDelete(h2, a).toList(), listOf(0L, 0L, 1L), "exclui A com contagem 1")
    eq(Harness.nativeRead(h1, a).storage(), 2L, "A ausente na outra instância")
    eq(Harness.nativeRead(h1, b).toList(), rb.toList(), "B preservado")
    eq(Harness.nativeDelete(h1, a).storage(), 2L, "exclusão repetida: NotFound")
    eq(Harness.nativeRead(h2, b).toList(), rb.toList(), "B ainda preservado")
    check(recordFiles(v2).map { it.name } == listOf(expectedName(rig, b)), "só o arquivo de B resta")
    eq(Harness.nativeDelete(h2, b).toList(), listOf(0L, 0L, 8L), "exclui B com contagem 8")
    check(recordFiles(v2).isEmpty(), "nenhum arquivo de registro resta")

    // Handle release is idempotent and stops use.
    v1.releaseNative(h1)
    v1.releaseNative(h1)
    eq(Harness.nativeRead(h1, a).storage(), 20L, "handle liberado falha com segurança")
    rig.vaults.remove(v1); rig.handles.remove(h1)
    rig.close()
}

private fun concurrency() {
    val rig = newRig()
    val (_, h1) = rig.open()
    val (_, h2) = rig.open()
    val r = Harness.nativeConcurrentCreate(h1, "subject-a", 16, 3)
    eq(listOf(r[2], r[3], r[4]), listOf(1L, 15L, 0L), "16 threads, 1 vencedor, 15 duplicidades")
    eq(Harness.nativeRead(h2, "subject-a").slice(0..2), listOf(0L, 0L, 3L), "vencedor íntegro (lote inteiro)")

    // Two instances at once on another subject.
    val pool = Executors.newFixedThreadPool(2)
    val results = try {
        listOf(h1, h2).map { h -> pool.submit<LongArray> { Harness.nativeConcurrentCreate(h, "subject-b", 8, 2) } }
            .map { it.get(60, TimeUnit.SECONDS) }
    } finally {
        pool.shutdownNow()
    }
    eq(results.sumOf { it[2] }, 1L, "duas instâncias: exatamente 1 vencedor no total")
    eq(results.sumOf { it[4] }, 0L, "sem erros inesperados")
    rig.close()
}

private fun interactionsWithoutDeadlock() {
    val rig = newRig()
    val (_, h1) = rig.open()
    val workers = 12
    val rounds = 25
    val bad = AtomicInteger()
    val inject = System.getProperty("vultus.inject.workerFailure") == "true"
    val pool = Executors.newFixedThreadPool(workers)
    try {
        val futures = (0 until workers).map { i ->
            pool.submit<Int> {
                var ops = 0
                repeat(rounds) { n ->
                    if (inject && i == 5 && n == 10) throw IllegalStateException("falha simulada de worker")
                    val ok = when (i % 4) {
                        // creators/deleters on one subject: never inconsistent
                        0, 1 -> Harness.nativeCreate(h1, "subject-shared", i, 1 + n % 3).storage().let { it == 0L || it == 1L }
                        2 -> Harness.nativeDelete(h1, "subject-shared").let {
                            // DeleteFailed only as CHANGED (the request stopped on purpose), never data loss.
                            it[0] == 0L || it[0] == 2L || (it[0] == 6L && it[1] == 3L)
                        }
                        // new vault instances running temporary recovery, plus independent subjects
                        else -> {
                            AndroidTemplateVault(rig.root, rig.scope, JceKeyProvider(rig.model), NioFileOps())
                            Harness.nativeCreate(h1, "subject-own-$i-$n", n, 1).storage() == 0L
                        }
                    }
                    if (!ok) bad.incrementAndGet()
                    ops++
                }
                ops
            }
        }
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(120)
        var completed = 0
        for (f in futures) {
            try {
                completed += f.get(maxOf(1L, deadline - System.nanoTime()), TimeUnit.NANOSECONDS)
            } catch (e: java.util.concurrent.ExecutionException) {
                throw AssertionError("FALHOU: worker falhou: " + (e.cause?.javaClass?.simpleName ?: "?"))
            } catch (e: java.util.concurrent.TimeoutException) {
                throw AssertionError("FALHOU: sem deadlock: tempo esgotado")
            }
        }
        eq(completed, workers * rounds, "todas as operações concorrentes contabilizadas")
    } finally {
        pool.shutdownNow()
    }
    eq(bad.get(), 0, "nenhum resultado inesperado nas interações concorrentes")
    // Every independently created subject is intact after all the recovery runs.
    var intact = 0
    for (i in listOf(3, 7, 11)) for (n in 0 until 25) {
        if (Harness.nativeRead(h1, "subject-own-$i-$n").storage() == 0L) intact++
    }
    eq(intact, 75, "recuperação de temporários nunca removeu escrita viva")
    rig.close()
}

private fun failuresAndTampering() {
    val rig = newRig()
    val (v, h) = rig.open()
    val a = "subject-a"
    val b = "subject-b"
    Harness.nativeCreate(h, a, 1, 2)
    Harness.nativeCreate(h, b, 2, 1)
    val ra = Harness.nativeRead(h, a).toList()
    val dir = v.storageDirectory()
    val fileA = File(dir, expectedName(rig, a))
    val fileB = File(dir, expectedName(rig, b))
    val original = fileA.readBytes()
    val beforeNames = recordFiles(v).map { it.name }.sorted()

    // Write failure (key unavailable): typed, no partial file, no overwrite, no leftovers.
    rig.model.failSeal.set(true)
    eq(Harness.nativeCreate(h, "subject-c", 5, 3).toList(), listOf(5L, 5L, 0L), "falha de chave indisponível no cadastro")
    eq(Harness.nativeCreate(h, a, 9, 8).storage(), 5L, "falha ao escrever sobre A existente: WriteFailed")
    rig.model.failSeal.set(false)
    eq(Harness.nativeRead(h, a).toList(), ra, "A intacto depois das falhas")
    eq(recordFiles(v).map { it.name }.sorted(), beforeNames, "nenhum arquivo parcial ou novo")
    check(dir.listFiles()!!.none { it.name.startsWith("tmp-") }, "sem temporários sobrando")

    // Interrupted write (half of the bytes persisted): typed failure, no record, no leftovers, and
    // an existing record is untouched; the subject can be created normally afterwards.
    rig.ops.failMidWrite.set(true)
    eq(Harness.nativeCreate(h, "subject-g", 6, 8).toList(), listOf(5L, 10L, 0L), "escrita interrompida: WriteFailed/IO")
    eq(Harness.nativeRead(h, "subject-g").storage(), 2L, "escrita interrompida não deixa registro parcial")
    check(dir.listFiles()!!.none { it.name.startsWith("tmp-") }, "sem temporário após escrita interrompida")
    rig.ops.failMidWrite.set(true)
    eq(Harness.nativeCreate(h, a, 9, 8).storage(), 5L, "escrita interrompida sobre A existente")
    eq(Harness.nativeRead(h, a).toList(), ra, "A intacto após escrita interrompida")
    eq(Harness.nativeCreate(h, "subject-g", 6, 8).toList(), listOf(0L, 0L, 8L), "cadastro normal depois da falha")
    eq(Harness.nativeDelete(h, "subject-g").toList(), listOf(0L, 0L, 8L), "limpa G")

    // Unexpected provider exception: generic failure, nothing sensitive in output.
    val err = ByteArrayOutputStream()
    val out = ByteArrayOutputStream()
    val oldErr = System.err
    val oldOut = System.out
    System.setErr(PrintStream(err)); System.setOut(PrintStream(out))
    rig.model.throwRuntime.set(true)
    val unexpected = Harness.nativeCreate(h, "subject-d", 1, 1)
    rig.model.throwRuntime.set(false)
    System.setErr(oldErr); System.setOut(oldOut)
    eq(unexpected.toList(), listOf(5L, 255L, 0L), "exceção inesperada vira falha genérica")
    check(!err.toString().contains(SENSITIVE) && !out.toString().contains(SENSITIVE), "texto da exceção não vaza para stdout/stderr")

    fun flip(i: Int): ByteArray = original.copyOf().also { it[i] = (it[i].toInt() xor 1).toByte() }
    // Tag and ciphertext flips: authentication failure; delete refuses and keeps the record.
    for (idx in listOf(original.size - 1, original.size - 20)) {
        fileA.writeBytes(flip(idx))
        val bytes = fileA.readBytes()
        eq(Harness.nativeRead(h, a).slice(0..1), listOf(3L, 6L), "adulteração no byte $idx: CorruptRecord/AuthFailed")
        eq(Harness.nativeDelete(h, a).slice(0..1), listOf(6L, 6L), "exclusão recusa registro que não autentica")
        check(fileA.readBytes().contentEquals(bytes), "registro adulterado não é removido")
    }
    // Header tampering (model name byte, dimension) is authenticated through the AAD.
    fileA.writeBytes(flip(15)) // inside the model name
    eq(Harness.nativeRead(h, a).storage(), 3L, "cabeçalho adulterado: CorruptRecord")
    // Unknown versions, truncated, oversized, extended.
    fileA.writeBytes(original.copyOf().also { it[5] = 9 })
    eq(Harness.nativeRead(h, a).slice(0..1), listOf(3L, 7L), "versão de envelope desconhecida")
    fileA.writeBytes(original.copyOfRange(0, original.size / 2))
    eq(Harness.nativeRead(h, a).storage(), 3L, "registro incompleto")
    fileA.writeBytes(ByteArray(0))
    eq(Harness.nativeRead(h, a).storage(), 3L, "arquivo vazio")
    fileA.writeBytes(ByteArray(MAX_ENVELOPE + 1))
    eq(Harness.nativeRead(h, a).slice(0..1), listOf(3L, 8L), "tamanho excessivo é recusado sem ler")
    fileA.writeBytes(original + byteArrayOf(0))
    eq(Harness.nativeRead(h, a).storage(), 3L, "bytes sobrando")
    // Record copied to another subject's name: context mismatch.
    fileA.writeBytes(original)
    fileB.writeBytes(original)
    eq(Harness.nativeRead(h, b).slice(0..1), listOf(3L, 6L), "arquivo de A sob o nome de B não autentica")
    eq(Harness.nativeRead(h, a).toList(), ra, "A original continua válido")

    // Different scope with the same keys and files: AAD (scope) differs.
    val other = AndroidTemplateVault(rig.root, rig.scope + "-other", JceKeyProvider(rig.model), NioFileOps())
    val oh = other.registerNative()
    val dirO = other.storageDirectory()
    check(dirO != dir, "escopos usam diretórios distintos")
    eq(Harness.nativeRead(oh, a).storage(), 2L, "escopo diferente não enxerga os registros")
    other.releaseNative(oh)

    // Service-level: a tampered record is never verified and never approved.
    val svcA = "subject-svc"
    eq(Harness.nativeServiceEnroll(h, svcA, 100)[0], 0L, "consumidor Rust cadastra via cofre")
    val ok = Harness.nativeServiceVerify(h, svcA, 104)
    eq(ok.toList().take(4), listOf(0L, 0L, 0L, 1L), "genuíno: Match, sem aprovação, OfflineUnattested")
    check(ok[4] > 900, "similaridade alta do genuíno")
    val cross = Harness.nativeServiceVerify(h, svcA, 207)
    eq(cross[1], 2L, "outra pessoa: NonMatch"); eq(cross[2], 0L, "sem aprovação")
    val svcFile = File(dir, expectedName(rig, svcA))
    val svcBytes = svcFile.readBytes()
    svcFile.writeBytes(svcBytes.copyOf().also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() })
    eq(Harness.nativeServiceVerify(h, svcA, 104).toList(), listOf(3L, 0L, 0L, 0L, 0L), "registro adulterado: sem relatório e sem aprovação")
    rig.close()
}

private fun keyLifecycle() {
    val rig = newRig()
    val (v, h) = rig.open()
    // New empty vault: reads create nothing; absence is plain NotFound.
    eq(Harness.nativeRead(h, "subject-a").storage(), 2L, "cofre novo: NotFound")
    check(rig.model.keys.isEmpty(), "leitura em cofre vazio não cria chaves")
    eq(Harness.nativeDelete(h, "subject-a").storage(), 2L, "cofre novo: exclusão NotFound")
    check(rig.model.keys.isEmpty(), "exclusão em cofre vazio não cria chaves")
    eq(Harness.nativeCreate(h, "subject-a", 1, 1).storage(), 0L, "primeiro cadastro provisiona as duas chaves")
    check(rig.model.keys.keys == setOf(KeyPurpose.DATA, KeyPurpose.INDEX), "chaves DATA e INDEX criadas")
    val before = recordFiles(v).associate { it.name to it.readBytes().toList() }
    val ra = Harness.nativeRead(h, "subject-a").toList()

    val provider = JceKeyProvider(rig.model)
    for (purpose in KeyPurpose.values()) {
        val key = provider.drop(purpose)!!
        // Lost key with records: never "empty", never recreated, nothing removed.
        eq(Harness.nativeRead(h, "subject-a").slice(0..1), listOf(4L, 4L), "$purpose perdida: leitura KEY_LOST")
        eq(Harness.nativeRead(h, "subject-ausente").slice(0..1), listOf(4L, 4L), "$purpose perdida: ausência não vira cofre vazio")
        eq(Harness.nativeCreate(h, "subject-z", 2, 1).slice(0..1), listOf(5L, 4L), "$purpose perdida: cadastro interrompido")
        eq(Harness.nativeDelete(h, "subject-a").slice(0..1), listOf(6L, 4L), "$purpose perdida: exclusão interrompida")
        check(!rig.model.keys.containsKey(purpose), "$purpose não foi recriada silenciosamente")
        eq(recordFiles(v).associate { it.name to it.readBytes().toList() }, before, "registros preservados com $purpose perdida")
        // A reopened vault reports the same.
        val (_, h2) = rig.open()
        eq(Harness.nativeRead(h2, "subject-a").slice(0..1), listOf(4L, 4L), "$purpose perdida: reabertura detecta")
        rig.model.keys[purpose] = key
        eq(Harness.nativeRead(h, "subject-a").toList(), ra, "$purpose restaurada: dados voltam")
    }
    rig.close()
}

private fun recoveryOfTemporaries() {
    val rig = newRig()
    val (v, h) = rig.open()
    Harness.nativeCreate(h, "subject-a", 1, 1)
    val stray = File(v.storageDirectory(), "tmp-deadbeef")
    stray.writeBytes(ByteArray(10) { 7 })
    check(stray.exists(), "temporário órfão plantado")
    val (_, h2) = rig.open()
    check(!stray.exists(), "abertura remove o temporário órfão")
    eq(Harness.nativeRead(h2, "subject-a").storage(), 0L, "registro final intacto após recuperação")
    rig.close()
}

private fun logsAreClean() {
    val rig = newRig()
    val (_, h) = rig.open()
    val err = ByteArrayOutputStream()
    val out = ByteArrayOutputStream()
    val oldErr = System.err
    val oldOut = System.out
    System.setErr(PrintStream(err)); System.setOut(PrintStream(out))
    try {
        Harness.nativeCreate(h, SENTINEL, 1, 2)
        Harness.nativeRead(h, SENTINEL)
        Harness.nativeRead(h, "subject-none")
        Harness.nativeDelete(h, SENTINEL)
    } finally {
        System.setErr(oldErr); System.setOut(oldOut)
    }
    val text = err.toString() + out.toString()
    check(!text.contains(SENTINEL) && !text.contains("VLTT"), "stdout/stderr sem identidade nem template")
    rig.close()
}

fun main() {
    val tests = listOf(
        "contrato, reabertura e exclusão" to ::contractAndRestart,
        "concorrência" to ::concurrency,
        "interações sem deadlock" to ::interactionsWithoutDeadlock,
        "falhas e adulteração" to ::failuresAndTampering,
        "ciclo de chaves" to ::keyLifecycle,
        "recuperação de temporários" to ::recoveryOfTemporaries,
        "logs limpos" to ::logsAreClean,
    )
    for ((name, t) in tests) {
        t()
        println("ok: $name")
    }
    println("VaultJniHostTest: $checks verificações, todas passaram")
}
