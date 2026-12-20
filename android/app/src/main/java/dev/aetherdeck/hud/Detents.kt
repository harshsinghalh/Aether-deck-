package dev.aetherdeck.hud

import android.annotation.TargetApi
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.provider.Settings
import android.view.HapticFeedbackConstants
import android.view.View

/** No effect builders on the touch path. Honor the system's haptic setting. */
internal class Detents(private val owner: View) {
    private val context = owner.context
    private val vibrator = context.getSystemService(Vibrator::class.java)
    private val available = vibrator?.hasVibrator() == true &&
        context.checkSelfPermission(android.Manifest.permission.VIBRATE) == PackageManager.PERMISSION_GRANTED
    private val effects = if (available && Build.VERSION.SDK_INT >= 31) compose() else null
    private var enabled = false

    @Suppress("DEPRECATION") // Compatibility with Android 10-12 haptic preferences.
    fun refresh() {
        enabled = available && owner.isHapticFeedbackEnabled && Settings.System.getInt(
            context.contentResolver, Settings.System.HAPTIC_FEEDBACK_ENABLED, 1) == 1
    }

    @TargetApi(31)
    private fun compose(): Array<VibrationEffect?> {
        val ids = intArrayOf(VibrationEffect.Composition.PRIMITIVE_TICK,
            VibrationEffect.Composition.PRIMITIVE_CLICK, VibrationEffect.Composition.PRIMITIVE_THUD)
        val supported = vibrator!!.arePrimitivesSupported(*ids)
        return Array(3) { index ->
            if (!supported[index]) null else VibrationEffect.startComposition()
                .addPrimitive(ids[index], if (index == 0) .35f else .56f).compose()
        }
    }

    fun play(control: Int) {
        if (!enabled) return
        val index = if (control == 0) 0 else if (control >= ControlMap.FIRST_TRIGGER) 2 else 1
        val effect = effects?.get(index)
        if (effect == null) owner.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        else vibrator?.vibrate(effect)
    }
}
