package tokyo.rider.remofrost

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject

/** Remo Frost(Android 版)の画面:開始/停止、接続先のアドレス、パスワード、許可の状態 */
class MainActivity : Activity() {

    private val ui = Handler(Looper.getMainLooper())
    private lateinit var stateText: TextView
    private lateinit var startBtn: Button
    private lateinit var addrBox: LinearLayout
    private lateinit var pwState: TextView
    private lateinit var permBox: LinearLayout
    private lateinit var errText: TextView
    private var lastAddrs = ""

    private val ICE = Color.parseColor("#8fdcff")
    private val TEXT = Color.parseColor("#eaf6ff")
    private val QUIET = Color.parseColor("#a9c4d6")

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Native.init(filesDir.absolutePath, deviceName())
        setContentView(build())
    }

    override fun onResume() {
        super.onResume()
        refresh()
    }

    override fun onPause() {
        super.onPause()
        ui.removeCallbacksAndMessages(null)
    }

    private fun deviceName(): String {
        val n = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
        return if (!n.isNullOrBlank()) n else "${Build.MANUFACTURER}-${Build.MODEL}"
    }

    /* ---------------- 画面の組み立て(Frost のすりガラス調) ---------------- */

    private fun dp(v: Int) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics).toInt()

    private fun glass(): GradientDrawable = GradientDrawable().apply {
        cornerRadius = dp(18).toFloat()
        setColor(Color.argb(46, 255, 255, 255))
        setStroke(dp(1), Color.argb(70, 255, 255, 255))
    }

    private fun card(title: String): LinearLayout {
        val c = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = glass()
            setPadding(dp(18), dp(16), dp(18), dp(16))
        }
        c.addView(label(title, 15f, TEXT, true))
        val lp = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        lp.topMargin = dp(14)
        c.layoutParams = lp
        return c
    }

    private fun label(t: String, size: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
        text = t
        textSize = size
        setTextColor(color)
        if (bold) typeface = Typeface.DEFAULT_BOLD
        setPadding(0, dp(4), 0, dp(4))
    }

    private fun button(t: String, primary: Boolean, onClick: () -> Unit) = Button(this).apply {
        text = t
        isAllCaps = false
        textSize = 15f
        setTextColor(if (primary) Color.parseColor("#06202f") else TEXT)
        background = GradientDrawable().apply {
            cornerRadius = dp(14).toFloat()
            if (primary) setColor(ICE) else { setColor(Color.argb(30, 255, 255, 255)); setStroke(dp(1), Color.argb(90, 255, 255, 255)) }
        }
        setPadding(dp(16), dp(10), dp(16), dp(10))
        val lp = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        lp.topMargin = dp(10)
        layoutParams = lp
        setOnClickListener { onClick() }
    }

    private fun build(): View {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(28), dp(20), dp(28))
        }
        root.addView(label("Remo Frost", 26f, TEXT, true))
        root.addView(label("この端末の画面を、ブラウザから見て操作できるようにします", 13f, QUIET))

        // 状態と開始/停止
        val main = card("状態")
        stateText = label("", 15f, ICE, true)
        main.addView(stateText)
        errText = label("", 13f, Color.parseColor("#ff9b9b"))
        errText.visibility = View.GONE
        main.addView(errText)
        startBtn = button("開始", true) { toggle() }
        main.addView(startBtn)
        root.addView(main)

        // 接続先のアドレス
        val addr = card("ブラウザで開くアドレス")
        addrBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        addr.addView(addrBox)
        addr.addView(label("同じ Wi-Fi の PC やスマホのブラウザで開き、ログイン名「remo」と下のパスワードで入ります。.local の名前で開けないときは IP の方を使ってください。", 12f, QUIET))
        addr.addView(button("証明書の導入ページ(QR コード付き)を開く", false) { openSetup() })
        root.addView(addr)

        // パスワード
        val pw = card("ログイン用のパスワード")
        pwState = label("", 13f, QUIET)
        pw.addView(pwState)
        val field = EditText(this).apply {
            hint = "6 文字以上"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            setTextColor(TEXT)
            setHintTextColor(QUIET)
        }
        pw.addView(field)
        pw.addView(button("このパスワードにする", false) {
            val err = Native.setPassword(field.text.toString())
            if (err.isEmpty()) { field.setText(""); toast("パスワードを設定しました(ログイン名は remo)") } else toast(err)
            refresh()
        })
        root.addView(pw)

        // 設定
        val opt = card("設定")
        opt.addView(Switch(this).apply {
            text = "見られている間は画面を消さない"
            textSize = 14f
            setTextColor(TEXT)
            isChecked = Prefs.keepAwake(this@MainActivity)
            setOnCheckedChangeListener { _, on -> Prefs.setKeepAwake(this@MainActivity, on) }
        })
        opt.addView(label("ブラウザから見ている人がいる間は、端末の画面を消しません。見始めたときに画面が消えていれば点けます(画面のロックは解除できません)。", 12f, QUIET))
        root.addView(opt)

        // 許可
        val perm = card("必要な許可")
        permBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        perm.addView(permBox)
        root.addView(perm)

        root.addView(label("© compact", 11f, QUIET).apply { gravity = Gravity.CENTER; setPadding(0, dp(18), 0, 0) })
        return ScrollView(this).apply { addView(root); isFillViewport = true }
    }

    /* ---------------- 状態の表示 ---------------- */

    private fun refresh() {
        ui.removeCallbacksAndMessages(null)
        val st = try { JSONObject(Native.status()) } catch (_: Exception) { JSONObject() }
        val running = RemoService.running && st.optBoolean("running")
        val viewers = st.optInt("viewers")
        stateText.text = when {
            running && viewers > 0 -> "共有中(見ている人 $viewers)"
            running -> "共有中(だれも見ていません)"
            else -> "停止中"
        }
        startBtn.text = if (running) "停止" else "開始"
        val err = Files.lastError.ifEmpty { st.optString("error") }
        errText.text = err
        errText.visibility = if (err.isEmpty()) View.GONE else View.VISIBLE

        // アドレス(変わったときだけ作り直す)
        val arr = st.optJSONArray("addresses")
        val key = arr?.toString() ?: ""
        if (key != lastAddrs) {
            lastAddrs = key
            addrBox.removeAllViews()
            if (arr == null || arr.length() == 0) addrBox.addView(label("Wi-Fi につながっていません", 13f, QUIET))
            for (i in 0 until (arr?.length() ?: 0)) {
                val o = arr!!.getJSONObject(i)
                val url = o.optString("url")
                addrBox.addView(label(o.optString("label"), 11f, QUIET))
                addrBox.addView(label(url, 16f, TEXT, true).apply {
                    setTextIsSelectable(true)
                    setOnClickListener { copy(url) }
                })
            }
        }
        pwState.text = if (st.optBoolean("password")) "設定済み(ログイン名は remo)" else "まだ設定していません。開始する前に設定してください"

        // 許可の一覧
        permBox.removeAllViews()
        permRow("ユーザー補助(タップ・文字入力)", a11yOn()) {
            startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
            toast("「Remo Frost(タップ・文字入力)」をオンにしてください")
        }
        if (Build.VERSION.SDK_INT >= 33) permRow("通知(共有中の表示)", granted(Manifest.permission.POST_NOTIFICATIONS)) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 2)
        }
        permRow("音声の取り込み(録音)", granted(Manifest.permission.RECORD_AUDIO)) {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 3)
        }
        if (Build.VERSION.SDK_INT == 29) permRow("ファイルの保存", granted(Manifest.permission.WRITE_EXTERNAL_STORAGE)) {
            requestPermissions(arrayOf(Manifest.permission.WRITE_EXTERNAL_STORAGE), 4)
        }
        val pm = getSystemService(PowerManager::class.java)
        permRow("電池の最適化から外す(止まりにくくする)", pm.isIgnoringBatteryOptimizations(packageName)) {
            startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))
        }
        ui.postDelayed({ refresh() }, 2000)
    }

    private fun permRow(name: String, ok: Boolean, fix: () -> Unit) {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(4), 0, dp(4))
        }
        row.addView(label(if (ok) "✓" else "!", 16f, if (ok) Color.parseColor("#7be3a6") else Color.parseColor("#ffcf7a"), true).apply { setPadding(0, 0, dp(10), 0) })
        row.addView(label(name, 14f, TEXT).apply { layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f) })
        if (!ok) row.addView(Button(this).apply {
            text = "許可する"
            isAllCaps = false
            textSize = 13f
            setTextColor(Color.parseColor("#06202f"))
            background = GradientDrawable().apply { cornerRadius = dp(12).toFloat(); setColor(ICE) }
            setPadding(dp(12), 0, dp(12), 0)
            setOnClickListener { fix() }
        })
        permBox.addView(row)
    }

    private fun granted(p: String) = checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED

    private fun a11yOn(): Boolean {
        val want = ComponentName(this, RemoAccessibility::class.java).flattenToString()
        val list = Settings.Secure.getString(contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES) ?: return false
        return list.split(':').any { it.equals(want, true) }
    }

    /* ---------------- 操作 ---------------- */

    private fun toggle() {
        if (RemoService.running) {
            startService(Intent(this, RemoService::class.java).setAction(RemoService.ACTION_STOP))
            ui.postDelayed({ refresh() }, 600)
            return
        }
        val st = try { JSONObject(Native.status()) } catch (_: Exception) { JSONObject() }
        if (!st.optBoolean("password")) { toast("先にログイン用のパスワードを設定してください"); return }
        if (!a11yOn()) toast("ユーザー補助がオフのため、見るだけになります(操作するにはオンにしてください)")
        Files.lastError = ""
        val mpm = getSystemService(MediaProjectionManager::class.java)
        @Suppress("DEPRECATION")
        startActivityForResult(mpm.createScreenCaptureIntent(), 1)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION") super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != 1) return
        if (resultCode != RESULT_OK || data == null) { toast("画面の共有が許可されませんでした"); return }
        val i = Intent(this, RemoService::class.java).putExtra(RemoService.EXTRA_CODE, resultCode).putExtra(RemoService.EXTRA_DATA, data)
        startForegroundService(i)
        ui.postDelayed({ refresh() }, 1200)
    }

    private fun openSetup() {
        val st = try { JSONObject(Native.status()) } catch (_: Exception) { JSONObject() }
        if (!RemoService.running) { toast("先に「開始」を押してください"); return }
        val u = st.optString("setup").ifEmpty { "http://127.0.0.1:8480/" }
        startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(u)))
    }

    private fun copy(t: String) {
        getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Remo Frost", t))
        toast("コピーしました")
    }

    private fun toast(t: String) = Toast.makeText(this, t, Toast.LENGTH_LONG).show()
}
