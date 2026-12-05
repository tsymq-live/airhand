package app.airhand.android.host

internal class Pacer(fps: Int) {
    private var period = periodOf(fps)

    private var next: Long? = null

    fun setFps(fps: Int) {
        period = periodOf(fps)
    }

    fun waitNanos(now: Long): Long = next?.let { maxOf(0L, it - period / 4 - now) } ?: 0L

    fun done(stamp: Long) {
        val base = next?.let { maxOf(stamp, it - period / 64) } ?: stamp
        next = base + period
    }

    private fun periodOf(fps: Int) = 1_000_000_000L / fps.coerceAtLeast(1)
}
