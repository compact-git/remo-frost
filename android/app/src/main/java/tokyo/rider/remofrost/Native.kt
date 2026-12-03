package tokyo.rider.remofrost

import java.nio.ByteBuffer

/** Remo Frost(Host)の本体(Rust)を呼び出す */
object Native {
    init {
        System.loadLibrary("remo")
    }

    @JvmStatic external fun init(home: String, name: String)
    /** 動かし始める。失敗したら理由、成功したら空文字 */
    @JvmStatic external fun start(downloads: String): String
    @JvmStatic external fun stop()
    /** 状態(JSON) */
    @JvmStatic external fun status(): String
    /** 失敗したら理由、成功したら空文字 */
    @JvmStatic external fun setPassword(pass: String): String
    @JvmStatic external fun pushFrame(buf: ByteBuffer, w: Int, h: Int, stride: Int)
    /** 見る側からの操作。timeoutMs 待って何もなければ null */
    @JvmStatic external fun nextEvent(timeoutMs: Long): String?
    @JvmStatic external fun setClipboard(text: String)
    @JvmStatic external fun setAudioAvailable(ok: Boolean)
    @JvmStatic external fun pushAudio(buf: ByteArray, len: Int)
}
