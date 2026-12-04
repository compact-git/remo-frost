package tokyo.rider.remofrost

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.graphics.PixelFormat
import android.view.Gravity
import android.view.View
import android.view.WindowManager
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
    }

    private var lastMask = 0

    // 指の動きを、離すのを待たずにその場で端末に伝える(続きのある線をつなげていく)
    private class Seg(val x: Float, val y: Float, val end: Boolean)
    private val queue = ArrayDeque<Seg>()
    private var stroke: GestureDescription.StrokeDescription? = null
    private var at = floatArrayOf(0f, 0f)
    private var busy = false
    private var lastSent = 0L

    override fun onServiceConnected() {
        instance = this
    }

    override fun onDestroy() {
        keepAwake(false)
        if (instance === this) instance = null
        super.onDestroy()
    }

    // 画面を消さないための、見えない小さな窓(ユーザー補助の重ね表示なので追加の許可は要らない)
    private var keepView: View? = null

    /** 見られている間は画面を消さない */
    fun keepAwake(on: Boolean) {
        if (on == (keepView != null)) return
        val wm = getSystemService(WindowManager::class.java)
        if (on) {
            val v = View(this)
            val lp = WindowManager.LayoutParams(
                1, 1,
                WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                    WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON or WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                PixelFormat.TRANSPARENT
            )
            lp.gravity = Gravity.TOP or Gravity.START
            try { wm.addView(v, lp); keepView = v } catch (_: Exception) {}
        } else {
            try { wm.removeView(keepView) } catch (_: Exception) {}
            keepView = null
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}

    /** 見る側のマウス(x, y は端末の画面の座標) */
    fun pointer(x0: Float, y0: Float, mask: Int) {
        val x = x0.coerceAtLeast(0f)
        val y = y0.coerceAtLeast(0f)
        val left = mask and 1 != 0
        val wasLeft = lastMask and 1 != 0
        when {
            left && !wasLeft -> { queue.clear(); stroke = null; busy = false; begin(x, y) }
            left && wasLeft -> {
                // まだ送っていない動きは、最新の位置だけにまとめる
                val last = queue.lastOrNull()
                if (last != null && !last.end) queue.removeLast()
                queue.addLast(Seg(x, y, false))
                pump()
            }
            !left && wasLeft -> { queue.addLast(Seg(x, y, true)); pump() }
        }
        val idle = stroke == null && !busy
        // 右ボタン = 戻る、中ボタン = ホーム
        if (mask and 4 != 0 && lastMask and 4 == 0) performGlobalAction(GLOBAL_ACTION_BACK)
        if (mask and 2 != 0 && lastMask and 2 == 0) performGlobalAction(GLOBAL_ACTION_HOME)
        // ホイール = 上下にスクロール(指で反対向きになぞる)
        if (idle && mask and 8 != 0 && lastMask and 8 == 0) swipe(x, y, x, y + 350f)
        if (idle && mask and 16 != 0 && lastMask and 16 == 0) swipe(x, y, x, (y - 350f).coerceAtLeast(0f))
        lastMask = mask
    }

    private fun line(x1: Float, y1: Float, x2: Float, y2: Float): Path {
        val p = Path()
        p.moveTo(x1, y1)
        // 長さ 0 の線は受け付けない端末があるので、ほんの少しだけ動かす
        if (x1 == x2 && y1 == y2) p.lineTo(x2 + 0.5f, y2) else p.lineTo(x2, y2)
        return p
    }

    private fun begin(x: Float, y: Float) {
        val s = GestureDescription.StrokeDescription(line(x, y, x, y), 0, 30, true)
        send(s, floatArrayOf(x + 0.5f, y))
    }

    private fun pump() {
        if (busy) return
        val cur = stroke ?: return
        val seg = queue.removeFirstOrNull() ?: return
        val now = SystemClock.uptimeMillis()
        val ms = if (seg.end) 40L else (now - lastSent).coerceIn(16, 120)
        val next = try {
            cur.continueStroke(line(at[0], at[1], seg.x, seg.y), 0, ms, !seg.end)
        } catch (_: Exception) {
            stroke = null; queue.clear(); return
        }
        val end = if (at[0] == seg.x && at[1] == seg.y) floatArrayOf(seg.x + 0.5f, seg.y) else floatArrayOf(seg.x, seg.y)
        if (seg.end) stroke = null
        send(next, end)
    }

    private fun send(s: GestureDescription.StrokeDescription, end: FloatArray) {
        busy = true
        lastSent = SystemClock.uptimeMillis()
        val ok = dispatchGesture(GestureDescription.Builder().addStroke(s).build(), object : GestureResultCallback() {
            override fun onCompleted(g: GestureDescription?) {
                busy = false
                pump()
            }
            override fun onCancelled(g: GestureDescription?) {
                busy = false
                stroke = null
                queue.clear()
            }
        }, null)
        if (!ok) { busy = false; stroke = null; queue.clear(); return }
        at = end
        if (s.willContinue()) stroke = s
    }

    private fun swipe(x1: Float, y1: Float, x2: Float, y2: Float) {
        dispatchGesture(GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(line(x1, y1, x2, y2), 0, 180)).build(), null, null)
    }

    fun releaseAll() {
        if (stroke != null || busy) queue.addLast(Seg(at[0], at[1], true))
        pump()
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
