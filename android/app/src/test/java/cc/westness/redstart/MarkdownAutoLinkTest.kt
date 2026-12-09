package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkdownAutoLinkTest {
    @Test
    fun safeAutoLinkHttpUrlAcceptsValidWebUrlsAndRejectsUnsafeOrIncomplete() {
        assertEquals(
            "https://github.com/bradwestness/folio-mcp/pull/17",
            safeAutoLinkHttpUrl("https://github.com/bradwestness/folio-mcp/pull/17"),
        )
        assertEquals("http://localhost:9123/healthz", safeAutoLinkHttpUrl("http://localhost:9123/healthz"))
        assertEquals("https://[::1]:8080/ok", safeAutoLinkHttpUrl("https://[::1]:8080/ok"))
        assertNull(safeAutoLinkHttpUrl("https://"))
        assertNull(safeAutoLinkHttpUrl("https://bad..host/path"))
        assertNull(safeAutoLinkHttpUrl("curl https://example.com"))
        assertNull(safeAutoLinkHttpUrl("javascript:alert(1)"))
        assertNull(safeAutoLinkHttpUrl("file:///etc/passwd"))
    }

    @Test
    fun appendFormattedRunsAutolinksBacktickBareAndAngleBracketUrls() {
        val text = buildAnnotatedString {
            appendFormattedRuns(
                line = "Opened PR #17 (`https://github.com/bradwestness/folio-mcp/pull/17`), see " +
                    "(https://en.wikipedia.org/wiki/Rust_(programming_language)). Also <https://example.com/a_b> " +
                    "and `curl https://ignored.example.com` and `javascript:alert(1)`.",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        val urls = text.getLinkAnnotations(0, text.length)
            .mapNotNull { (it.item as? LinkAnnotation.Url)?.url }
        assertEquals(
            listOf(
                "https://github.com/bradwestness/folio-mcp/pull/17",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://example.com/a_b",
            ),
            urls,
        )
    }

    @Test
    fun appendFormattedRunsPreservesExplicitMarkdownLinkWithFormattedLabelsAndNoNestedLinks() {
        val backtickLink = buildAnnotatedString {
            appendFormattedRuns(
                line = "[`https://a.example.com`](https://b.example.com)",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        val urls = backtickLink.getLinkAnnotations(0, backtickLink.length)
            .mapNotNull { (it.item as? LinkAnnotation.Url)?.url }
        assertEquals(listOf("https://b.example.com"), urls)
        assertEquals(" https://a.example.com ", backtickLink.text)
        assertTrue(backtickLink.spanStyles.any { it.item.fontFamily == FontFamily.Monospace })

        val formattedLabels = buildAnnotatedString {
            appendFormattedRuns(
                line = "[**Important** Docs](https://example.com) and [~~old~~](https://old.example.com) " +
                    "and [See \$x^2\$](https://math.example.com) and " +
                    "[See https://a.example.com and <https://b.example.com>](https://c.example.com)",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals(
            "Important Docs and old and See x2 and See https://a.example.com and <https://b.example.com>",
            formattedLabels.text,
        )
        assertEquals(
            listOf(
                "https://example.com",
                "https://old.example.com",
                "https://math.example.com",
                "https://c.example.com",
            ),
            formattedLabels.getLinkAnnotations(0, formattedLabels.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )
        assertTrue(formattedLabels.spanStyles.any { it.item.fontWeight == FontWeight.Bold })
        assertTrue(formattedLabels.spanStyles.any { it.item.textDecoration == TextDecoration.LineThrough })
        assertTrue(
            formattedLabels.spanStyles.any {
                it.item.fontFamily == FontFamily.Serif && it.item.fontStyle == FontStyle.Italic
            },
        )
    }

    @Test
    fun appendFormattedRunsAutolinksUrlsInsideAllEmphasisAndStrikethroughDelimiters() {
        val cases = listOf(
            "**See https://github.com/org/repo**" to "https://github.com/org/repo",
            "**https://example.com/bold**" to "https://example.com/bold",
            "__See https://example.com/a_b__" to "https://example.com/a_b",
            "__https://example.com/under__" to "https://example.com/under",
            "~~See https://example.com/~user~~" to "https://example.com/~user",
            "~~https://example.com/strike~~" to "https://example.com/strike",
            "*See https://example.com/italic*" to "https://example.com/italic",
            "*https://example.com/italic-only*" to "https://example.com/italic-only",
            "***See https://example.com/bold-italic***" to "https://example.com/bold-italic",
            "***https://example.com/bi-only***" to "https://example.com/bi-only",
        )
        for ((input, expectedUrl) in cases) {
            val text = buildAnnotatedString {
                appendFormattedRuns(
                    line = input,
                    codeBg = Color.DarkGray,
                    primaryColor = Color.Cyan,
                )
            }
            val urls = text.getLinkAnnotations(0, text.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url }
            assertEquals("Expected autolink for $input", listOf(expectedUrl), urls)
        }

        val italic = buildAnnotatedString {
            appendFormattedRuns(
                line = "*See https://example.com/italic*",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertTrue(italic.spanStyles.any { it.item.fontStyle == FontStyle.Italic })

        val boldItalic = buildAnnotatedString {
            appendFormattedRuns(
                line = "***https://example.com/bi***",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertTrue(
            boldItalic.spanStyles.any {
                it.item.fontWeight == FontWeight.Bold && it.item.fontStyle == FontStyle.Italic
            },
        )

        val strike = buildAnnotatedString {
            appendFormattedRuns(
                line = "~~https://example.com/strike~~",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertTrue(strike.spanStyles.any { it.item.textDecoration == TextDecoration.LineThrough })
    }

    @Test
    fun appendFormattedRunsPreservesDollarsInUrlsAndSkipsCodeInsideEmphasis() {
        val dollarLine = "See https://api.example.com/items?\$filter=a and https://api.example.com/items?\$select=b " +
            "plus https://example.com/?a=\$x&b=\$y and <https://example.com/\$a\$> and " +
            "[docs](https://example.com/?a=\$x&b=\$y)"
        val text = buildAnnotatedString {
            appendFormattedRuns(
                line = dollarLine,
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        val urls = text.getLinkAnnotations(0, text.length)
            .mapNotNull { (it.item as? LinkAnnotation.Url)?.url }
        assertEquals(
            listOf(
                "https://api.example.com/items?\$filter=a",
                "https://api.example.com/items?\$select=b",
                "https://example.com/?a=\$x&b=\$y",
                "https://example.com/\$a\$",
                "https://example.com/?a=\$x&b=\$y",
            ),
            urls,
        )

        val boldWithCode = buildAnnotatedString {
            appendFormattedRuns(
                line = "**Use `a**b` and [docs](https://example.com/a**b)**",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals("Use  a**b  and docs", boldWithCode.text)
        assertEquals(
            listOf("https://example.com/a**b"),
            boldWithCode.getLinkAnnotations(0, boldWithCode.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )
    }

    @Test
    fun appendFormattedRunsDoesNotSwallowUrlsLinksOrCodeAfterEarlierDollar() {
        val bareAfterDollar = buildAnnotatedString {
            appendFormattedRuns(
                line = "Total is \$5, see https://api.example.com/items?\$filter=a",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals("Total is \$5, see https://api.example.com/items?\$filter=a", bareAfterDollar.text)
        assertFalse(bareAfterDollar.spanStyles.any { it.item.fontFamily == FontFamily.Serif })
        assertEquals(
            listOf("https://api.example.com/items?\$filter=a"),
            bareAfterDollar.getLinkAnnotations(0, bareAfterDollar.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )

        val linkAfterDollar = buildAnnotatedString {
            appendFormattedRuns(
                line = "Compare \$5 with [docs](https://example.com/?\$filter=a) and `\$HOME` and <https://example.com/?\$a=1>",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals("Compare \$5 with docs and  \$HOME  and https://example.com/?\$a=1", linkAfterDollar.text)
        assertFalse(linkAfterDollar.spanStyles.any { it.item.fontFamily == FontFamily.Serif })
        assertEquals(
            listOf("https://example.com/?\$filter=a", "https://example.com/?\$a=1"),
            linkAfterDollar.getLinkAnnotations(0, linkAfterDollar.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )

        val mixed = buildAnnotatedString {
            appendFormattedRuns(
                line = "Total is \$5, see https://api.example.com/items?\$filter=a and \$x^2\$",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals(
            listOf("https://api.example.com/items?\$filter=a"),
            mixed.getLinkAnnotations(0, mixed.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )
        assertTrue(mixed.spanStyles.any { it.item.fontFamily == FontFamily.Serif })
    }

    @Test
    fun appendFormattedRunsHandlesBalancedParenLinkDestinationsAndPathologicalInputs() {
        val balanced = buildAnnotatedString {
            appendFormattedRuns(
                line = "([Rust](https://en.wikipedia.org/wiki/Rust_(programming_language))) and " +
                    "[String](https://learn.microsoft.com/en-us/dotnet/api/system.string(v=vs.110))",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals("(Rust) and String", balanced.text)
        assertEquals(
            listOf(
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://learn.microsoft.com/en-us/dotnet/api/system.string(v=vs.110)",
            ),
            balanced.getLinkAnnotations(0, balanced.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )

        val unclosedLinks = buildAnnotatedString {
            appendFormattedRuns(
                line = "[a](".repeat(20_000),
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals(80_000, unclosedLinks.text.length)

        val badBareThenValid = buildAnnotatedString {
            appendFormattedRuns(
                line = "https://x,:".repeat(10_000) + "https://example.com",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals(
            listOf("https://example.com"),
            badBareThenValid.getLinkAnnotations(0, badBareThenValid.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )

        val manyParens = buildAnnotatedString {
            appendFormattedRuns(
                line = "https://example.com/" + ")".repeat(50_000),
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals(
            listOf("https://example.com/"),
            manyParens.getLinkAnnotations(0, manyParens.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )
    }

    @Test
    fun appendFormattedRunsStaysLinearOnDollarsInsideLinkLabelsAndEmphasisSplitUrls() {
        val linkLabelUrls = buildAnnotatedString {
            appendFormattedRuns(
                line = "[Check https://api.example.com/?\$filter=a and https://api.example.com/?\$select=b](https://docs.example.com)",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertEquals(
            "Check https://api.example.com/?\$filter=a and https://api.example.com/?\$select=b",
            linkLabelUrls.text,
        )
        assertFalse(linkLabelUrls.spanStyles.any { it.item.fontFamily == FontFamily.Serif })
        assertEquals(
            listOf("https://docs.example.com"),
            linkLabelUrls.getLinkAnnotations(0, linkLabelUrls.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )

        val linkLabelFlood = buildAnnotatedString {
            appendFormattedRuns(
                line = "[\$a" + " https://a.com/?\$x".repeat(5_000) + " \$](https://example.com)",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertFalse(linkLabelFlood.spanStyles.any { it.item.fontFamily == FontFamily.Serif })
        assertEquals(
            listOf("https://example.com"),
            linkLabelFlood.getLinkAnnotations(0, linkLabelFlood.length)
                .mapNotNull { (it.item as? LinkAnnotation.Url)?.url },
        )

        val starSplitUrlFlood = buildAnnotatedString {
            appendFormattedRuns(
                line = "* https://a.com/?*x\$y ".repeat(5_000) + " \$",
                codeBg = Color.DarkGray,
                primaryColor = Color.Cyan,
            )
        }
        assertFalse(starSplitUrlFlood.spanStyles.any { it.item.fontFamily == FontFamily.Serif })
        assertTrue(starSplitUrlFlood.spanStyles.any { it.item.fontStyle == FontStyle.Italic })
    }
}
