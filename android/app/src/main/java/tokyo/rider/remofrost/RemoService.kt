package tokyo.rider.remofrost

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.DisplayMetrics
import android.view.WindowManager

/**
 * 画面の共有を受け持つ常駐サービス。
 * 画面を取り込んで本体(Rust)に渡し、見る側からの操作をユーザー補助のサービスに渡す。
 */
class RemoService : Service() {

    companion object {
        const val EXTRA_CODE = "code"
        const val EXTRA_DATA = "data"
        const val ACTION_STOP = "tokyo.rider.remofrost.STOP"
        private const val CHANNEL = "remo"
        private const val MAX_SIDE = 1600

        @Volatile var running = false
            private set
    }

    private var projection: MediaProjection? = null
    private var display: VirtualDisplay? = null
    private var reader: ImageReader? = null
    private lateinit var thread: HandlerThread
    private lateinit var handler: Handler
    private var scale = 1f
    private var lastFrame = 0L
    @Volatile private var alive = false
    private var multicast: WifiManager.MulticastLock? = null
    private var wake: PowerManager.WakeLock? = null
    private var audio: AudioRecord? = null
    private val main = Handler(Looper.getMainLooper())
    private var clipFromViewer: String? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (alive) return START_NOT_STICKY
        startForeground(1, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)

        val code = intent?.getIntExtra(EXTRA_CODE, Activity.RESULT_CANCELED) ?: Activity.RESULT_CANCELED
        val data: Intent? = if (Build.VERSION.SDK_INT >= 33) intent?.getParcelableExtra(EXTRA_DATA, Intent::class.java)
        else @Suppress("DEPRECATION") intent?.getParcelableExtra(EXTRA_DATA)
        if (code != Activity.RESULT_OK || data == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        val mpm = getSystemService(MediaProjectionManager::class.java)
        val p = mpm.getMediaProjection(code, data)
        if (p == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        projection = p
        alive = true
        running = true

        thread = HandlerThread("remo-capture").also { it.start() }
        handler = Handler(thread.looper)
        p.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                main.post { stopSelf() }
            }
        }, handler)

        // 名前の告知(mDNS)のため、マルチキャストを受け取れるようにする
        val wifi = applicationContext.getSystemService(WifiManager::class.java)
        multicast = wifi?.createMulticastLock("remo")?.apply { setReferenceCounted(false); acquire() }
        wake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "remo:server").apply { setReferenceCounted(false); acquire() }

        startCapture()
        Native.setAudioAvailable(checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
        val err = Native.start(Files.downloads(this))
        if (err.isNotEmpty()) {
            Files.lastError = err
            stopSelf()
            return START_NOT_STICKY
        }
        Thread(::eventLoop, "remo-events").start()
        Thread(::audioLoop, "remo-audio").start()
        val cm = getSystemService(ClipboardManager::class.java)
        cm.addPrimaryClipChangedListener(clipListener)
        main.post(watchViewers)
        return START_NOT_STICKY
    }

    /* ---------------- 見られている間は画面を消さない ---------------- */

    private var watching = 0
    private var screenLock: PowerManager.WakeLock? = null
    private val watchViewers = object : Runnable {
        override fun run() {
            if (!alive) return
            val n = Regex("\"viewers\":(\\d+)").find(Native.status())?.groupValues?.get(1)?.toIntOrNull() ?: 0
            val keep = n > 0 && Prefs.keepAwake(this@RemoService)
            val pm = getSystemService(PowerManager::class.java)
            // だれかが見始めたとき、画面が消えていたら点ける
            if (n > 0 && watching == 0 && !pm.isInteractive) {
                @Suppress("DEPRECATION")
                pm.newWakeLock(PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP, "remo:wake").acquire(3000)
            }
            watching = n
            val a11y = RemoAccessibility.instance
            if (a11y != null) {
                a11y.keepAwake(keep)
                screenLock?.release(); screenLock = null
            } else if (keep && screenLock == null) {
                // ユーザー補助がオフのときの代わり
                @Suppress("DEPRECATION")
                screenLock = pm.newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "remo:keep").apply { setReferenceCounted(false); acquire() }
            } else if (!keep) {
                screenLock?.release(); screenLock = null
            }
            main.postDelayed(this, 1500)
        }
    }

    private val clipListener = ClipboardManager.OnPrimaryClipChangedListener {
        val cm = getSystemService(ClipboardManager::class.java)
        val t = cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString() ?: return@OnPrimaryClipChangedListener
        if (t != clipFromViewer) Native.setClipboard(t)
    }

    /* ---------------- 画面 ---------------- */

    private fun realSize(): Pair<Int, Int> {
        val wm = getSystemService(WindowManager::class.java)
        return if (Build.VERSION.SDK_INT >= 30) {
            val b = wm.maximumWindowMetrics.bounds
            Pair(b.width(), b.height())
        } else {
            val m = DisplayMetrics()
            @Suppress("DEPRECATION") wm.defaultDisplay.getRealMetrics(m)
            Pair(m.widthPixels, m.heightPixels)
        }
    }

    private fun startCapture() {
        val (rw, rh) = realSize()
        scale = minOf(1f, MAX_SIDE.toFloat() / maxOf(rw, rh))
        val w = ((rw * scale).toInt() / 2) * 2
        val h = ((rh * scale).toInt() / 2) * 2
        val r = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2)
        r.setOnImageAvailableListener({ ir ->
            val img = try { ir.acquireLatestImage() } catch (_: Exception) { null } ?: return@setOnImageAvailableListener
            try {
                val now = SystemClock.uptimeMillis()
                // 1 秒に 20 枚まで
                if (now - lastFrame >= 50) {
                    lastFrame = now
                    val plane = img.planes[0]
                    Native.pushFrame(plane.buffer, img.width, img.height, plane.rowStride)
                }
            } finally {
                img.close()
            }
        }, handler)
        val dpi = resources.displayMetrics.densityDpi
        val old = display
        if (old == null) {
            display = projection?.createVirtualDisplay("remo", w, h, dpi, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, r.surface, null, handler)
        } else {
            old.resize(w, h, dpi)
            old.surface = r.surface
        }
        reader?.close()
        reader = r
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        // 画面が回ったら、取り込む大きさも合わせる
        if (alive) handler.post { startCapture() }
    }

    /* ---------------- 見る側からの操作 ---------------- */

    /** 文字として入れるキーなら、その文字(Unicode)。そうでなければ -1 */
    private fun printable(sym: Int): Int = when {
        sym in 0x20..0x7e || sym in 0xa0..0xff -> sym
        sym and 0xff000000.toInt() == 0x01000000 -> sym and 0x00ffffff
        else -> -1
    }

    private fun eventLoop() {
        // 続けて届いた文字(日本語の変換結果など)は、まとめて1回で入れる
        val text = StringBuilder()
        fun flush() {
            if (text.isEmpty()) return
            val t = text.toString()
            text.setLength(0)
            val a = RemoAccessibility.instance ?: return
            main.post { a.insert(t) }
        }
        while (alive) {
            val ev = Native.nextEvent(if (text.isEmpty()) 500 else 60)
            if (ev == null) { flush(); continue }
            val a11y = RemoAccessibility.instance
            when (ev[0]) {
                'p' -> {
                    flush()
                    val f = ev.split(' ')
                    if (f.size == 4 && a11y != null) {
                        val x = f[1].toFloat() / scale
                        val y = f[2].toFloat() / scale
                        val m = f[3].toInt()
                        main.post { a11y.pointer(x, y, m) }
                    }
                }
                'k' -> {
                    val f = ev.split(' ')
                    if (f.size == 3) {
                        val sym = f[1].toLong().toInt()
                        val down = f[2] == "1"
                        val cp = printable(sym)
                        if (cp > 0) {
                            if (down) text.appendCodePoint(cp)
                        } else {
                            flush()
                            if (a11y != null) main.post { a11y.key(sym, down) }
                        }
                    }
                }
                'c' -> {
                    flush()
                    val t = if (ev.length > 2) ev.substring(2) else ""
                    main.post {
                        clipFromViewer = t
                        getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Remo Frost", t))
                    }
                }
                'r' -> { flush(); if (a11y != null) main.post { a11y.releaseAll() } }
            }
        }
    }

    /* ---------------- 音声 ---------------- */

    private fun audioLoop() {
        val buf = ByteArray(3840)
        while (alive) {
            val wanted = Native.status().contains("\"audio_wanted\":true")
            val rec = audio
            if (wanted && rec == null) {
                audio = openAudio()
                if (audio == null) {
                    Native.setAudioAvailable(false)
                    SystemClock.sleep(1000)
                }
                continue
            }
            if (!wanted && rec != null) {
                rec.stop(); rec.release(); audio = null
                continue
            }
            if (rec == null) { SystemClock.sleep(400); continue }
            val n = rec.read(buf, 0, buf.size)
            if (n > 0) Native.pushAudio(buf, n)
        }
        audio?.let { it.stop(); it.release() }
        audio = null
    }

    private fun openAudio(): AudioRecord? {
        val p = projection ?: return null
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) return null
        return try {
            val cfg = AudioPlaybackCaptureConfiguration.Builder(p)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .build()
            val fmt = AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(48000).setChannelMask(AudioFormat.CHANNEL_IN_STEREO).build()
            val min = AudioRecord.getMinBufferSize(48000, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT)
            val r = AudioRecord.Builder().setAudioFormat(fmt).setBufferSizeInBytes(maxOf(min, 3840 * 8)).setAudioPlaybackCaptureConfig(cfg).build()
            r.startRecording()
            r
        } catch (_: Exception) {
            null
        }
    }

    /* ---------------- 通知・終了 ---------------- */

    private fun notification(): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "画面の共有", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, RemoService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat)
            .setContentTitle("Remo Frost")
            .setContentText("この端末の画面を共有しています")
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "停止", stop).build())
            .setOngoing(true)
            .build()
    }

    override fun onDestroy() {
        alive = false
        running = false
        main.removeCallbacks(watchViewers)
        RemoAccessibility.instance?.keepAwake(false)
        screenLock?.release(); screenLock = null
        try { getSystemService(ClipboardManager::class.java).removePrimaryClipChangedListener(clipListener) } catch (_: Exception) {}
        Native.stop()
        display?.release(); display = null
        reader?.close(); reader = null
        projection?.stop(); projection = null
        multicast?.release(); wake?.release()
        if (::thread.isInitialized) thread.quitSafely()
        super.onDestroy()
    }
}
