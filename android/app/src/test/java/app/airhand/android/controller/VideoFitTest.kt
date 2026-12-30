package app.airhand.android.controller

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class VideoFitTest {
    @Test fun viewportLimitsOnlyAutoAndKeepsTheSourceAspectRatio() {
        val phone = VideoFit.Viewport(2400, 1080)
        assertEquals(1080, phone.limit(3840, 2160, 0, true))
        assertEquals(720, phone.limit(3840, 2160, 720, true))
        assertEquals(0, phone.limit(3840, 2160, 0, false))
        assertEquals(1440, phone.limit(3840, 2160, 1440, false))
        assertEquals(607, phone.limit(2160, 3840, 1440, true))
        assertEquals(360, VideoFit.Viewport(320, 180).limit(1920, 1080, 0, true))
        assertEquals(0, phone.limit(1280, 720, 0, true))
        assertEquals(1440, phone.limit(0, 0, 1440, true))
        val zoom = phone.copy(zoom = 1.2f)
        assertEquals(1440, zoom.limit(3840, 2160, 1080, true))
        assertEquals(1440, zoom.limit(3840, 2160, 0, true))
        assertEquals(0, zoom.limit(3840, 2160, 0, false))
    }

    private val landscape4k = { w: Int, h: Int -> w <= 4096 && h <= 2304 }

    private val blocks1080p = { w: Int, h: Int -> w <= 4096 && h <= 4096 && ((w + 15) / 16) * ((h + 15) / 16) <= 8160 }

    @Test
    fun keepsTheRequestWhenItFits() {
        assertEquals(1080, VideoFit.maxShort(1080, 2400, 1080) { _, _ -> true })
        assertEquals(0, VideoFit.maxShort(1080, 2400, 0) { _, _ -> true })
        assertEquals(720, VideoFit.maxShort(1080, 2400, 720, blocks1080p))
        assertEquals(1080, VideoFit.maxShort(1920, 1080, 1080) { w, h -> w <= 1920 && h <= 1088 })
        assertEquals(0, VideoFit.maxShort(2400, 1080, 0, landscape4k))
    }

    @Test
    fun shrinksAPortraitPhoneUntilTheDecoderTakesIt() {
        val s = VideoFit.maxShort(1080, 2400, 1080, landscape4k)
        assertTrue("got $s", s in 1000 until 1080)
        VideoFit.sizes(1080, 2400, s).forEach { (w, h) -> assertTrue("${w}x$h", landscape4k(w, h)) }

        assertEquals(s, VideoFit.maxShort(1080, 2400, 0, landscape4k))
        assertEquals(s, VideoFit.maxShort(1080, 2400, 1440, landscape4k))

        val b = VideoFit.maxShort(1080, 2400, 1080, blocks1080p)
        assertTrue("got $b", b in 720 until 1080)
        VideoFit.sizes(1080, 2400, b).forEach { (w, h) -> assertTrue("${w}x$h", blocks1080p(w, h)) }
        assertTrue(VideoFit.sizes(1080, 2400, b + 8).any { (w, h) -> !blocks1080p(w, h) })
    }

    @Test
    fun shrinksA4kDesktopForA1080pDecoder() {
        val s = VideoFit.maxShort(3840, 2160, 1440, blocks1080p)
        assertTrue("got $s", s in 1000..1080)
        VideoFit.sizes(3840, 2160, s).forEach { (w, h) -> assertTrue("${w}x$h", blocks1080p(w, h)) }
    }

    @Test
    fun givesUpWhenNothingReasonableFits() {
        assertEquals(1080, VideoFit.maxShort(1080, 2400, 1080) { _, _ -> false })
        assertEquals(0, VideoFit.maxShort(0, 0, 0) { _, _ -> false })
    }

    @Test
    fun sizesMatchBothHosts() {
        assertEquals(listOf(1088 to 2400, 1080 to 2400), VideoFit.sizes(1080, 2400, 0))
        assertEquals(listOf(720 to 1600, 720 to 1600), VideoFit.sizes(1080, 2400, 720))
        assertEquals(listOf(1920 to 1088, 1920 to 1080), VideoFit.sizes(3840, 2160, 1080))
    }

    @Test
    fun stricter() {
        assertEquals(720, VideoFit.stricter(0, 720))
        assertEquals(720, VideoFit.stricter(720, 0))
        assertEquals(720, VideoFit.stricter(1080, 720))
        assertEquals(0, VideoFit.stricter(0, 0))
    }

    @Test
    fun looser() {
        assertEquals(0, VideoFit.looser(0, 720))
        assertEquals(0, VideoFit.looser(720, 0))
        assertEquals(1440, VideoFit.looser(1080, 1440))
        assertEquals(1440, VideoFit.looser(1440, 1080))
    }

    @Test
    fun zoomAsksForTheNextStepUpToNative() {
        assertEquals(1080, VideoFit.zoomMaxShort(3840, 2160, 1920f, 1080f))
        assertEquals(1080, VideoFit.zoomMaxShort(3840, 2160, 1920f * 1.03f, 1080f * 1.03f))
        assertEquals(1440, VideoFit.zoomMaxShort(3840, 2160, 1920f * 1.2f, 1080f * 1.2f))
        assertEquals(0, VideoFit.zoomMaxShort(3840, 2160, 1920f * 1.5f, 1080f * 1.5f))
        assertEquals(0, VideoFit.zoomMaxShort(2560, 1440, 3840f, 2160f))
        assertEquals(720, VideoFit.zoomMaxShort(2560, 1440, 1280f, 720f))
        assertEquals(0, VideoFit.zoomMaxShort(1080, 2400, 2070f, 4600f))
        assertEquals(0, VideoFit.zoomMaxShort(0, 0, 100f, 100f))
    }

    @Test
    fun zoomNeverLowersTheChosenQuality() {
        assertEquals(0, VideoFit.looser(0, VideoFit.zoomMaxShort(3840, 2160, 2304f, 1296f)))
        assertEquals(2160, VideoFit.looser(2160, VideoFit.zoomMaxShort(3840, 2160, 2304f, 1296f)))
        assertEquals(1440, VideoFit.looser(1080, VideoFit.zoomMaxShort(3840, 2160, 2304f, 1296f)))
    }
}
