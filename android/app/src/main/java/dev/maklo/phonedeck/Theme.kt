package dev.maklo.phonedeck

import android.content.Context
import android.graphics.ColorMatrix
import android.graphics.ColorMatrixColorFilter
import android.graphics.Paint
import android.graphics.Typeface

/**
 * Monochrome theme for an always-on OLED screen.
 *
 * - The background is pure black: an OLED pixel showing black is switched off
 *   (no light, no power, no wear).
 * - Hierarchy comes from brightness, not colour: values that change are white,
 *   labels grey, structure barely visible. Static elements are kept dim because
 *   static bright pixels are what burns in.
 */
object Theme {
    const val BLACK = 0xFF000000.toInt()

    /** Live values, selected tab, pressed buttons. */
    const val WHITE = 0xFFFFFFFF.toInt()

    /** Secondary text: artist, detail lines, notification body. */
    const val TEXT_2 = 0xFFB0B0B0.toInt()

    /** Static labels: tile titles, units, inactive tabs. */
    const val TEXT_3 = 0xFF707070.toInt()

    /** Second chart series (the first is white). */
    const val SERIES_2 = 0xFF8A8A8A.toInt()

    /** Outlines and separators: just enough to see the structure. */
    const val LINE = 0xFF262626.toInt()

    /** Chart grid and empty tracks: almost invisible. */
    const val FAINT = 0xFF141414.toInt()

    val light: Typeface = Typeface.create("sans-serif-light", Typeface.NORMAL)
    val regular: Typeface = Typeface.create("sans-serif", Typeface.NORMAL)
    val medium: Typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    val condensed: Typeface = Typeface.create("sans-serif-condensed", Typeface.NORMAL)

    /**
     * Applied to the whole content as a layer paint: turns everything grey,
     * including colour emoji in labels from the PC and system widgets.
     */
    val grayscale = Paint().apply {
        colorFilter = ColorMatrixColorFilter(ColorMatrix().apply { setSaturation(0f) })
    }

    fun dp(context: Context, v: Float) = v * context.resources.displayMetrics.density

    fun textPaint(context: Context, sizeDp: Float, color: Int, face: Typeface = regular) =
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = dp(context, sizeDp)
            this.color = color
            typeface = face
        }
}
