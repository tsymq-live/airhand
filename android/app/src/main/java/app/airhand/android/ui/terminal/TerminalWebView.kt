package app.airhand.android.ui.terminal

import android.annotation.SuppressLint
import android.content.Context
import android.content.MutableContextWrapper
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.ViewGroup
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.annotation.RequiresApi
import app.airhand.android.BuildConfig
import org.json.JSONObject
import org.json.JSONTokener

@SuppressLint("SetJavaScriptEnabled", "ViewConstructor")
class TerminalWebView(app: Context, fontSize: Int, private val listener: Listener) : WebView(MutableContextWrapper(app)) {
    interface Listener {
        fun onReady(cols: Int, rows: Int, measured: Boolean)

        fun onData(data: String)

        fun onSize(cols: Int, rows: Int)

        fun onAck(term: Int, offset: Long)
        fun onTap()
        fun onLongPress()

        fun onFont(size: Int)
        fun onBell()

        fun onGone()
    }

    private val main = Handler(Looper.getMainLooper())
    private val appContext = app.applicationContext
    private var ready = false
    private var released = false

    private val pending = ArrayList<String>()

    init {
        if (BuildConfig.DEBUG) setWebContentsDebuggingEnabled(true)
        setBackgroundColor(BACKGROUND)
        isFocusable = false
        isFocusableInTouchMode = false
        isLongClickable = false
        setOnLongClickListener { true }
        overScrollMode = OVER_SCROLL_NEVER
        isVerticalScrollBarEnabled = false
        isHorizontalScrollBarEnabled = false
        settings.apply {
            javaScriptEnabled = true
            allowFileAccess = false
            allowContentAccess = false
            domStorageEnabled = false
            setSupportZoom(false)
            builtInZoomControls = false
            displayZoomControls = false
            textZoom = 100
            setSupportMultipleWindows(false)
            javaScriptCanOpenWindowsAutomatically = false
            cacheMode = WebSettings.LOAD_NO_CACHE
        }
        addJavascriptInterface(Bridge(), "AirhandAndroid")
        webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean = true

            @RequiresApi(Build.VERSION_CODES.O)
            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                Log.w(TAG, "the terminal page's renderer is gone (crashed: ${detail.didCrash()})")
                if (!released) listener.onGone()
                return true
            }
        }
        loadUrl("file:///android_asset/terminal/index.html?font=$fontSize")
    }

    private inner class Bridge {
        @JavascriptInterface
        fun post(json: String) {
            main.post { if (!released) handle(json) }
        }
    }

    private fun handle(json: String) {
        val m = runCatching { JSONObject(json) }.getOrNull() ?: return
        when (m.optString("t")) {
            "ready" -> {
                ready = true
                pending.forEach { evaluateJavascript(it, null) }
                pending.clear()
                listener.onReady(m.optInt("cols"), m.optInt("rows"), m.optBoolean("measured"))
            }
            "data" -> m.optString("d").takeIf { it.isNotEmpty() }?.let(listener::onData)
            "size" -> listener.onSize(m.optInt("cols"), m.optInt("rows"))
            "ack" -> listener.onAck(m.optInt("term"), m.optLong("offset"))
            "tap" -> listener.onTap()
            "longPress" -> listener.onLongPress()
            "font" -> listener.onFont(m.optInt("size"))
            "bell" -> listener.onBell()
        }
    }

    fun call(fn: String, vararg args: Any?) {
        if (released) return
        val script = "airhand.$fn(" + args.joinToString(",") { js(it) } + ")"
        if (ready) evaluateJavascript(script, null) else pending += script
    }

    fun copyText(max: Int, done: (String) -> Unit) {
        if (!ready || released) {
            done("")
            return
        }
        evaluateJavascript("airhand.copyText($max)") { r ->
            done(runCatching { JSONTokener(r).nextValue() as? String }.getOrNull() ?: "")
        }
    }

    fun attach(activity: Context) {
        (parent as? ViewGroup)?.removeView(this)
        (context as MutableContextWrapper).baseContext = activity
    }

    fun detach() {
        (parent as? ViewGroup)?.removeView(this)
        (context as MutableContextWrapper).baseContext = appContext
    }

    fun release() {
        if (released) return
        released = true
        pending.clear()
        detach()
        removeJavascriptInterface("AirhandAndroid")
        stopLoading()
        destroy()
    }

    companion object {
        private const val TAG = "airhand"

        const val BACKGROUND = 0xFF111815.toInt()

        private fun js(v: Any?): String = when (v) {
            null -> "null"
            is Boolean, is Int, is Long -> v.toString()
            is JSONObject -> v.toString()
            else -> JSONObject.quote(v.toString())
        }
    }
}
