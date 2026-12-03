package tokyo.rider.remofrost

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/**
 * ユーザー補助のサービス:見る側からのタップ・スワイプ・文字入力を、この端末で行う
 */
class RemoAccessibility : AccessibilityService() {

    companion object {
        @Volatile var instance: RemoAccessibility? = null

        // 見る側の特殊キー(ブラウザの Android 用ボタン)
        const val KEY_BACK = 0x1008FF26
        const val KEY_HOME = 0x1008FF18
        const val KEY_RECENTS = 0x1008FF7F
        const val KEY_NOTIFICATIONS = 0x1008FF90
        const val KEY_LOCK = 0x1008FF2D
    }

    private val points = ArrayList<FloatArray>()
    private var downAt = 0L
    private var lastMask = 0

    override fun onServiceConnected() {
        instance = this
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}

    /** 見る側のマウス(x, y は端末の画面の座標) */
    fun pointer(x: Float, y: Float, mask: Int) {
        val left = mask and 1 != 0
        val wasLeft = lastMask and 1 != 0
        when {
            left && !wasLeft -> {
                points.clear()
                points.add(floatArrayOf(x, y))
                downAt = SystemClock.uptimeMillis()
            }
            left && wasLeft -> {
                val p = points.last()
                if (Math.hypot((x - p[0]).toDouble(), (y - p[1]).toDouble()) > 3 && points.size < 400) {
                    points.add(floatArrayOf(x, y))
                }
            }
            !left && wasLeft -> {
                points.add(floatArrayOf(x, y))
                val ms = (SystemClock.uptimeMillis() - downAt).coerceIn(1, 59_000)
                stroke(points, ms)
                points.clear()
            }
        }
        // 右ボタン = 戻る、中ボタン = ホーム
        if (mask and 4 != 0 && lastMask and 4 == 0) performGlobalAction(GLOBAL_ACTION_BACK)
        if (mask and 2 != 0 && lastMask and 2 == 0) performGlobalAction(GLOBAL_ACTION_HOME)
        // ホイール = 上下にスクロール(指で反対向きになぞる)
        if (mask and 8 != 0 && lastMask and 8 == 0) swipe(x, y, x, y + 400f, 180)
        if (mask and 16 != 0 && lastMask and 16 == 0) swipe(x, y, x, y - 400f, 180)
        lastMask = mask
    }

    private fun swipe(x1: Float, y1: Float, x2: Float, y2: Float, ms: Long) {
        stroke(listOf(floatArrayOf(x1, y1), floatArrayOf(x2, y2.coerceAtLeast(0f))), ms)
    }

    private fun stroke(pts: List<FloatArray>, ms: Long) {
        if (pts.isEmpty()) return
        val path = Path()
        path.moveTo(pts[0][0].coerceAtLeast(0f), pts[0][1].coerceAtLeast(0f))
        // 動かなかったタップでも、ごく短い線にする(長さ 0 の線は無視される端末がある)
        if (pts.size == 1 || pts.all { it[0] == pts[0][0] && it[1] == pts[0][1] }) {
            path.lineTo(pts[0][0].coerceAtLeast(0f) + 0.5f, pts[0][1].coerceAtLeast(0f))
        } else {
            for (i in 1 until pts.size) path.lineTo(pts[i][0].coerceAtLeast(0f), pts[i][1].coerceAtLeast(0f))
        }
        val g = GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(path, 0, ms)).build()
        dispatchGesture(g, null, null)
    }

    fun releaseAll() {
        if (lastMask and 1 != 0 && points.isNotEmpty()) {
            stroke(points, (SystemClock.uptimeMillis() - downAt).coerceIn(1, 59_000))
        }
        points.clear()
        lastMask = 0
    }

    /** 見る側のキー(押したときだけ処理する) */
    fun key(sym: Int, down: Boolean) {
        if (!down) return
        when (sym) {
            KEY_BACK, 0xff1b -> performGlobalAction(GLOBAL_ACTION_BACK)
            KEY_HOME -> performGlobalAction(GLOBAL_ACTION_HOME)
            KEY_RECENTS -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            KEY_NOTIFICATIONS -> performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS)
            KEY_LOCK -> performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN)
            0xff08 -> backspace()
            0xffff -> deleteForward()
            0xff0d, 0xff8d -> enter()
            0xff09 -> insert("\t")
            else -> {
                val cp = when {
                    sym in 0x20..0xff -> sym
                    sym and 0xff000000.toInt() == 0x01000000 -> sym and 0x00ffffff
                    else -> -1
                }
                if (cp > 0) insert(String(Character.toChars(cp)))
            }
        }
    }

    private fun focused(): AccessibilityNodeInfo? = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)

    private fun current(n: AccessibilityNodeInfo): String {
        if (Build.VERSION.SDK_INT >= 26 && n.isShowingHintText) return ""
        return n.text?.toString() ?: ""
    }

    private fun setText(n: AccessibilityNodeInfo, text: String, cursor: Int) {
        val args = Bundle()
        args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
        n.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
        val sel = Bundle()
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        n.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
    }

    private fun range(n: AccessibilityNodeInfo, len: Int): Pair<Int, Int> {
        var s = n.textSelectionStart
        var e = n.textSelectionEnd
        if (s < 0 || e < 0 || s > len || e > len) { s = len; e = len }
        return Pair(minOf(s, e), maxOf(s, e))
    }

    fun insert(t: String) {
        val n = focused() ?: return
        val cur = current(n)
        val (s, e) = range(n, cur.length)
        setText(n, cur.substring(0, s) + t + cur.substring(e), s + t.length)
    }

    private fun backspace() {
        val n = focused() ?: return
        val cur = current(n)
        val (s, e) = range(n, cur.length)
        if (s != e) { setText(n, cur.substring(0, s) + cur.substring(e), s); return }
        if (s == 0) return
        val prev = cur.offsetByCodePoints(s, -1)
        setText(n, cur.substring(0, prev) + cur.substring(s), prev)
    }

    private fun deleteForward() {
        val n = focused() ?: return
        val cur = current(n)
        val (s, e) = range(n, cur.length)
        if (s != e) { setText(n, cur.substring(0, s) + cur.substring(e), s); return }
        if (s >= cur.length) return
        val next = cur.offsetByCodePoints(s, 1)
        setText(n, cur.substring(0, s) + cur.substring(next), s)
    }

    private fun enter() {
        val n = focused() ?: return
        if (Build.VERSION.SDK_INT >= 30 && n.actionList.any { it.id == android.R.id.accessibilityActionImeEnter }) {
            n.performAction(android.R.id.accessibilityActionImeEnter)
        } else if (n.isMultiLine) {
            insert("\n")
        }
    }
}
