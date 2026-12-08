package app.airhand.android.core

import android.app.Activity
import android.content.Context
import android.os.Build
import android.util.DisplayMetrics
import android.view.WindowManager

object ScreenMetrics {
    fun displaySizePx(context: Context): Pair<Int, Int>? {
        val wm = context.getSystemService(WindowManager::class.java)
        if (wm != null) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val b = wm.maximumWindowMetrics.bounds
                if (b.width() > 0 && b.height() > 0) return b.width() to b.height()
            } else {
                @Suppress("DEPRECATION")
                val display = wm.defaultDisplay
                if (display != null) {
                    val dm = DisplayMetrics()
                    @Suppress("DEPRECATION")
                    display.getRealMetrics(dm)
                    if (dm.widthPixels > 0 && dm.heightPixels > 0) return dm.widthPixels to dm.heightPixels
                }
            }
        }
        return context.resources?.displayMetrics
            ?.takeIf { it.widthPixels > 0 && it.heightPixels > 0 }
            ?.let { it.widthPixels to it.heightPixels }
    }

    fun windowSizePx(activity: Activity): Pair<Int, Int>? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val b = activity.windowManager.currentWindowMetrics.bounds
            if (b.width() > 0 && b.height() > 0) return b.width() to b.height()
        }
        if (activity.isInMultiWindowMode) {
            val decor = activity.window?.decorView
            if (decor != null && decor.width > 0 && decor.height > 0) {
                return decor.width to decor.height
            }
        }
        return displaySizePx(activity)
    }
}
