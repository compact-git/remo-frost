package tokyo.rider.remofrost

import android.content.Context

/** アプリの設定 */
object Prefs {
    private fun sp(c: Context) = c.getSharedPreferences("remo", Context.MODE_PRIVATE)

    /** 見られている間は画面を消さない(既定はオン) */
    fun keepAwake(c: Context) = sp(c).getBoolean("keep_awake", true)
    fun setKeepAwake(c: Context, on: Boolean) = sp(c).edit().putBoolean("keep_awake", on).apply()
}
