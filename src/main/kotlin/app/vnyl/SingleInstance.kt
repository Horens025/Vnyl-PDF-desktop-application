package app.vnyl

import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.io.PrintWriter
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.channels.FileChannel
import java.nio.channels.FileLock
import java.nio.file.StandardOpenOption
import java.security.SecureRandom
import javax.swing.SwingUtilities

/**
 * Ensures only one Vnyl desktop process runs per user session on Windows.
 * Secondary launches forward their CLI document paths over an authenticated loopback
 * socket to open as new tabs inside the already-running window.
 */
object SingleInstance {
    private var lockChannel: FileChannel? = null
    private var fileLock: FileLock? = null
    private var serverSocket: ServerSocket? = null
    private var token: String = ""

    @Volatile
    private var listener: ((List<File>) -> Unit)? = null
    private val queuedFiles = mutableListOf<File>()

    private fun appStateDir(): File {
        val base = System.getenv("LOCALAPPDATA")?.takeIf { it.isNotBlank() }
            ?: System.getProperty("user.home")
        return File(base, "Vnyl").apply { mkdirs() }
    }

    private fun lockFile(): File = File(appStateDir(), "vnyl.lock")
    private fun ipcFile(): File = File(appStateDir(), "vnyl.ipc")

    fun filterSupportedDocs(args: Array<String>): List<File> = args.mapNotNull { raw ->
        val f = File(raw)
        val ext = f.extension.lowercase()
        if (f.isFile && (ext == "pdf" || ext == "docx" || ext == "doc")) f.absoluteFile else null
    }

    /**
     * Returns `true` if this process became the primary instance, or `false` if it
     * forwarded args to an already-running primary instance and should exit immediately.
     */
    fun tryAcquireOrForward(args: Array<String>): Boolean {
        val dir = appStateDir()
        val lf = lockFile()
        val ch = try {
            FileChannel.open(
                lf.toPath(),
                StandardOpenOption.CREATE,
                StandardOpenOption.READ,
                StandardOpenOption.WRITE,
            )
        } catch (_: Throwable) {
            return true
        }

        val lock = try {
            ch.tryLock()
        } catch (_: Throwable) {
            null
        }

        if (lock == null) {
            runCatching { ch.close() }
            if (forwardToPrimary(args)) {
                return false
            }
            // Stale or unreachable IPC — try once more briefly before starting standalone
            Thread.sleep(250)
            if (forwardToPrimary(args)) {
                return false
            }
            return true
        }

        lockChannel = ch
        fileLock = lock
        token = buildString {
            val rnd = SecureRandom()
            val bytes = ByteArray(16)
            rnd.nextBytes(bytes)
            for (b in bytes) append(String.format("%02x", b))
        }

        val srv = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        serverSocket = srv
        val tmpIpc = File(dir, "vnyl.ipc.tmp")
        tmpIpc.writeText("${srv.localPort}\n$token\n")
        tmpIpc.renameTo(ipcFile())

        Thread({
            while (!srv.isClosed) {
                try {
                    val client = srv.accept()
                    handleClient(client)
                } catch (_: Throwable) {
                    if (srv.isClosed) break
                }
            }
        }, "vnyl-single-instance").apply {
            isDaemon = true
            start()
        }

        Runtime.getRuntime().addShutdownHook(Thread { shutdown() })
        return true
    }

    private fun handleClient(client: Socket) {
        client.use { sock ->
            sock.soTimeout = 2000
            val reader = BufferedReader(InputStreamReader(sock.getInputStream(), Charsets.UTF_8))
            val out = PrintWriter(sock.getOutputStream(), true, Charsets.UTF_8)
            val auth = reader.readLine() ?: return
            if (auth != token) return

            val files = mutableListOf<File>()
            while (true) {
                val line = reader.readLine() ?: break
                if (line == "END") break
                if (line.startsWith("OPEN\t")) {
                    val f = File(line.removePrefix("OPEN\t"))
                    if (f.isFile) files.add(f)
                }
            }
            out.println("OK")
            dispatchFiles(files)
        }
    }

    private fun dispatchFiles(files: List<File>) {
        val activeListener: ((List<File>) -> Unit)?
        synchronized(queuedFiles) {
            activeListener = listener
            if (activeListener == null) {
                queuedFiles.addAll(files)
                return
            }
        }
        SwingUtilities.invokeLater { activeListener?.invoke(files) }
    }

    fun setListener(cb: (List<File>) -> Unit) {
        val pending: List<File>
        synchronized(queuedFiles) {
            listener = cb
            pending = queuedFiles.toList()
            queuedFiles.clear()
        }
        if (pending.isNotEmpty()) {
            SwingUtilities.invokeLater { cb(pending) }
        }
    }

    private fun forwardToPrimary(args: Array<String>): Boolean {
        val docs = filterSupportedDocs(args)
        for (attempt in 0 until 5) {
            val f = ipcFile()
            if (f.isFile) {
                val lines = runCatching { f.readLines() }.getOrNull().orEmpty()
                val port = lines.getOrNull(0)?.trim()?.toIntOrNull()
                val secret = lines.getOrNull(1)?.trim()
                if (port != null && !secret.isNullOrBlank()) {
                    val sent = runCatching {
                        Socket(InetAddress.getByName("127.0.0.1"), port).use { sock ->
                            sock.soTimeout = 2000
                            val pw = PrintWriter(sock.getOutputStream(), true, Charsets.UTF_8)
                            val br = BufferedReader(InputStreamReader(sock.getInputStream(), Charsets.UTF_8))
                            pw.println(secret)
                            if (docs.isEmpty()) {
                                pw.println("FOCUS")
                            } else {
                                for (doc in docs) {
                                    pw.println("OPEN\t${doc.absolutePath}")
                                }
                            }
                            pw.println("END")
                            pw.flush()
                            br.readLine() == "OK"
                        }
                    }.getOrDefault(false)
                    if (sent) return true
                }
            }
            Thread.sleep(100)
        }
        return false
    }

    fun shutdown() {
        runCatching { serverSocket?.close() }
        runCatching { ipcFile().delete() }
        runCatching { fileLock?.release() }
        runCatching { lockChannel?.close() }
    }
}
