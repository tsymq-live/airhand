package app.airhand.android.ui.session

class ScreenOrientation {
    private var remote: Boolean? = null

    private var chosen: Boolean? = null

    val landscape: Boolean get() = chosen ?: remote ?: true

    fun remote(width: Int, height: Int) {
        if (width <= 0 || height <= 0) return
        val l = width >= height
        if (l == remote) return
        remote = l
        chosen = null
    }

    fun toggle() {
        chosen = !landscape
    }
}
