package app.airhand.android.ui.session

import app.airhand.android.core.OsKind

class ScreenOrientation(initialOs: OsKind = OsKind.UNKNOWN) {
    private var defaultLandscape: Boolean = defaultLandscapeFor(initialOs)

    var chosen: Boolean? = null
        private set

    val landscape: Boolean get() = chosen ?: defaultLandscape

    fun remoteOs(os: OsKind) {
        if (os == OsKind.UNKNOWN) return
        defaultLandscape = defaultLandscapeFor(os)
    }

    fun toggle(currentLandscape: Boolean = landscape) {
        chosen = !currentLandscape
    }

    fun set(landscape: Boolean) {
        chosen = landscape
    }

    fun clearChoice() {
        chosen = null
    }

    companion object {
        fun defaultLandscapeFor(os: OsKind): Boolean = !os.isPhone
    }
}
