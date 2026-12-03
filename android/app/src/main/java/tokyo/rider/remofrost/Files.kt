package tokyo.rider.remofrost

import android.content.Context
import android.os.Environment
import java.io.File

object Files {
    @Volatile var lastError = ""

    /** 受け取ったファイルの保存先(「ダウンロード」の中の Remo) */
    fun downloads(c: Context): String {
        val d = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "Remo")
        return try {
            d.mkdirs()
            if (d.isDirectory && d.canWrite()) d.absolutePath else File(c.getExternalFilesDir(null), "Remo").apply { mkdirs() }.absolutePath
        } catch (_: Exception) {
            File(c.getExternalFilesDir(null), "Remo").apply { mkdirs() }.absolutePath
        }
    }
}
