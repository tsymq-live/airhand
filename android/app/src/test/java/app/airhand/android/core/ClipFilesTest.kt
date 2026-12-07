package app.airhand.android.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ClipFilesTest {
    @Test
    fun pathSegmentValidationRejectsTraversalAndControlChars() {
        assertTrue(ClipFiles.isValidSegment("report.pdf"))
        assertTrue(ClipFiles.isValidPath(listOf("docs", "2026", "report.pdf")))

        assertFalse(ClipFiles.isValidSegment(""))
        assertFalse(ClipFiles.isValidSegment("."))
        assertFalse(ClipFiles.isValidSegment(".."))
        assertFalse(ClipFiles.isValidSegment("a/b"))
        assertFalse(ClipFiles.isValidSegment("a\\b"))
        assertFalse(ClipFiles.isValidSegment("C:foo"))
        assertFalse(ClipFiles.isValidSegment("bad\u0000name"))
        assertFalse(ClipFiles.isValidSegment("line\nbreak"))

        assertFalse(ClipFiles.isValidPath(emptyList()))
        assertFalse(ClipFiles.isValidPath(listOf("ok", "..", "etc")))
        assertFalse(ClipFiles.isValidPath(List(ClipFiles.MAX_PATH_DEPTH + 1) { "a" }))
    }

    @Test
    fun sanitizeOfferNameHandlesUnsafeCharsAndDeduplicates() {
        val used = HashSet<String>()
        assertEquals("a_b_c_d", ClipFiles.sanitizeOfferName("a/b\\c:d", used))
        assertEquals("file", ClipFiles.sanitizeOfferName("..", used))
        assertEquals("file (2)", ClipFiles.sanitizeOfferName(".", used))
        assertEquals("file (3)", ClipFiles.sanitizeOfferName("   ", used))

        assertEquals("photo.jpg", ClipFiles.sanitizeOfferName("photo.jpg", used))
        assertEquals("photo (2).jpg", ClipFiles.sanitizeOfferName("photo.jpg", used))
        assertEquals("photo (3).jpg", ClipFiles.sanitizeOfferName("photo.jpg", used))
    }
}
