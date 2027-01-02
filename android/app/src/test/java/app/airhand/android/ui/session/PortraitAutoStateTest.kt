package app.airhand.android.ui.session

import app.airhand.android.core.VirtualDisplayRes
import app.airhand.android.core.PhoneScreenMode
import app.airhand.android.core.PortraitAutoState
import app.airhand.android.core.PrivacyState
import app.airhand.android.core.VirtualDisplayState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PortraitAutoStateTest {
    @Test
    fun portraitPresetRequestsPrivacyUnlessBlockedOrAlreadyActive() {
        assertTrue(VirtualDisplayRes.needsPortraitPrivacy(1440, 3468, null, null))
        assertTrue(VirtualDisplayRes.needsPortraitPrivacy(1080, 1920, null, PrivacyState.OFF))
        assertFalse(VirtualDisplayRes.needsPortraitPrivacy(1920, 1080, null, PrivacyState.OFF))
        assertFalse(VirtualDisplayRes.needsPortraitPrivacy(0, 0, null, null))
        assertFalse(VirtualDisplayRes.needsPortraitPrivacy(1080, 1920, false, PrivacyState.OFF))
        for (state in listOf(PrivacyState.NOT_ALLOWED, PrivacyState.UNAVAILABLE, PrivacyState.ON,
            PrivacyState.STARTING, PrivacyState.SCREEN_ONLY)) {
            assertFalse(VirtualDisplayRes.needsPortraitPrivacy(1080, 1920, null, state))
        }
    }

    @Test
    fun defaultDesktopKeepsPrivacyWhenRotated() {
        var state = PortraitAutoState()

        val (entered, enterEff) = state.onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        )
        state = entered

        assertTrue(state.inPortrait)
        assertTrue(state.active)
        assertTrue(state.ownsVirtualEnable)
        assertTrue(state.ownsVirtualResolution)
        assertTrue(state.ownsPrivacyEnable)
        assertEquals(PhoneScreenMode.PORTRAIT, state.effectiveMatchMode(PhoneScreenMode.OFF))
        assertEquals(true, enterEff.virtualDisplayOn)
        assertEquals(true, enterEff.privacyOn)

        val (exited, exitEff) = state.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = true,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.ON,
        )

        assertFalse(exited.inPortrait)
        assertFalse(exited.active)
        assertEquals(PhoneScreenMode.OFF, exited.effectiveMatchMode(PhoneScreenMode.OFF))
        assertNull(exitEff.privacyOn)
        assertEquals(true, exitEff.virtualDisplayOn)
    }

    @Test
    fun existingVirtualDisplayRestoresBaseResolutionAndKeepsVirtualOn() {
        for (baseMode in listOf(PhoneScreenMode.LANDSCAPE, PhoneScreenMode.OFF)) {
            val (entered, enterEff) = PortraitAutoState().onOrientationChanged(
                portrait = true,
                eligible = true,
                currentVirtualActive = true,
                currentPrivacyActive = false,
                baseMatchMode = baseMode,
                virtualState = VirtualDisplayState.ON,
                privacyState = PrivacyState.OFF,
            )

            assertTrue(entered.active)
            assertFalse(entered.ownsVirtualEnable)
            assertTrue(entered.ownsVirtualResolution)
            assertTrue(entered.ownsPrivacyEnable)
            assertEquals(PhoneScreenMode.PORTRAIT, entered.effectiveMatchMode(baseMode))
            assertEquals(true, enterEff.virtualDisplayOn)
            assertEquals(true, enterEff.privacyOn)

            val (exited, exitEff) = entered.onOrientationChanged(
                portrait = false,
                eligible = true,
                currentVirtualActive = true,
                currentPrivacyActive = true,
                baseMatchMode = baseMode,
                virtualState = VirtualDisplayState.ON,
                privacyState = PrivacyState.ON,
            )

            assertFalse(exited.active)
            assertEquals(baseMode, exited.effectiveMatchMode(baseMode))
            assertNull(exitEff.privacyOn)
            assertEquals(true, exitEff.virtualDisplayOn)
        }
    }

    @Test
    fun existingPrivacyAlreadyOnOnlySwitchesAndRestoresResolution() {
        val (entered, enterEff) = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = true,
            baseMatchMode = PhoneScreenMode.LANDSCAPE,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.ON,
        )

        assertTrue(entered.active)
        assertFalse(entered.ownsVirtualEnable)
        assertTrue(entered.ownsVirtualResolution)
        assertFalse(entered.ownsPrivacyEnable)
        assertEquals(true, enterEff.virtualDisplayOn)
        assertNull(enterEff.privacyOn)

        val (exited, exitEff) = entered.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = true,
            baseMatchMode = PhoneScreenMode.LANDSCAPE,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.ON,
        )

        assertFalse(exited.active)
        assertNull(exitEff.privacyOn)
        assertEquals(true, exitEff.virtualDisplayOn)
    }

    @Test
    fun existingPortraitPresetOnlyTogglesPrivacyWithoutExtraVirtualCommand() {
        val (entered, enterEff) = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.PORTRAIT,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.OFF,
        )

        assertTrue(entered.active)
        assertFalse(entered.ownsVirtualEnable)
        assertFalse(entered.ownsVirtualResolution)
        assertTrue(entered.ownsPrivacyEnable)
        assertNull(enterEff.virtualDisplayOn)
        assertEquals(true, enterEff.privacyOn)

        val (exited, exitEff) = entered.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = true,
            baseMatchMode = PhoneScreenMode.PORTRAIT,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.ON,
        )

        assertFalse(exited.active)
        assertNull(exitEff.privacyOn)
        assertNull(exitEff.virtualDisplayOn)
    }

    @Test
    fun startupRaceConnectPreparedSuppressesDuplicateHostOffCommands() {
        var state = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = null,
            privacyState = null,
        ).first

        assertTrue(state.pendingVirtualSync)
        assertTrue(state.pendingPrivacySync)
        assertTrue(state.wantsVirtualOnConnect(baseVirtualWanted = false))
        assertTrue(state.wantsPrivacyOnConnect(basePrivacyWanted = false))

        state = state.onConnectPrepared(sentVirtual = true, sentPrivacy = true)
        assertFalse(state.pendingVirtualSync)
        assertFalse(state.pendingPrivacySync)

        val (afterPrivOff, eff1) = state.onHostStatus(
            eligible = true,
            virtualState = null,
            privacyState = PrivacyState.OFF,
        )
        assertNull(eff1.virtualDisplayOn)
        assertNull(eff1.privacyOn)

        val (afterVdOff, eff2) = afterPrivOff.onHostStatus(
            eligible = true,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        )
        assertNull(eff2.virtualDisplayOn)
        assertNull(eff2.privacyOn)
        assertTrue(afterVdOff.active)
    }

    @Test
    fun latePortraitRotationPendingWaitsForBothHostStatusesInEitherOrder() {
        val pending = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = null,
            privacyState = null,
        ).first

        // Order 1: Privacy(OFF) arrives before VirtualDisplay(OFF)
        val (s1, eff1) = pending.onHostStatus(
            eligible = true,
            virtualState = null,
            privacyState = PrivacyState.OFF,
        )
        assertNull(eff1.virtualDisplayOn)
        assertNull(eff1.privacyOn)
        assertTrue(s1.pendingVirtualSync)
        assertTrue(s1.pendingPrivacySync)

        val (s2, eff2) = s1.onHostStatus(
            eligible = true,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        )
        assertEquals(true, eff2.virtualDisplayOn)
        assertEquals(true, eff2.privacyOn)
        assertFalse(s2.pendingVirtualSync)
        assertFalse(s2.pendingPrivacySync)

        // Order 2: VirtualDisplay(OFF) arrives before Privacy(OFF)
        val (r1, rev1) = pending.onHostStatus(
            eligible = true,
            virtualState = VirtualDisplayState.OFF,
            privacyState = null,
        )
        assertEquals(true, rev1.virtualDisplayOn)
        assertNull(rev1.privacyOn)
        assertFalse(r1.pendingVirtualSync)
        assertTrue(r1.pendingPrivacySync)

        val (r2, rev2) = r1.onHostStatus(
            eligible = true,
            virtualState = VirtualDisplayState.STARTING,
            privacyState = PrivacyState.OFF,
        )
        assertNull(rev2.virtualDisplayOn)
        assertEquals(true, rev2.privacyOn)
        assertFalse(r2.pendingPrivacySync)
    }

    @Test
    fun gracefulDegradationWhenPrivacyNotAllowedOrVirtualUnavailable() {
        val (noPriv, enterEff) = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.NOT_ALLOWED,
        )
        assertTrue(noPriv.active)
        assertTrue(noPriv.ownsVirtualEnable)
        assertTrue(noPriv.ownsVirtualResolution)
        assertFalse(noPriv.ownsPrivacyEnable)
        assertEquals(true, enterEff.virtualDisplayOn)
        assertNull(enterEff.privacyOn)

        val (_, exitEff) = noPriv.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.NOT_ALLOWED,
        )
        assertNull(exitEff.privacyOn)
        assertEquals(false, exitEff.virtualDisplayOn)

        // Late NOT_ALLOWED on host after starting in portrait
        val pending = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = null,
            privacyState = null,
        ).first
        val (degraded, degEff) = pending.onHostStatus(
            eligible = true,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.NOT_ALLOWED,
        )
        assertTrue(degraded.active)
        assertFalse(degraded.ownsPrivacyEnable)
        assertEquals(true, degEff.virtualDisplayOn)
        assertNull(degEff.privacyOn)

        // VirtualDisplay UNAVAILABLE does nothing
        val (unavail, unavailEff) = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.UNAVAILABLE,
            privacyState = PrivacyState.UNAVAILABLE,
        )
        assertTrue(unavail.inPortrait)
        assertFalse(unavail.active)
        assertNull(unavailEff.virtualDisplayOn)
        assertNull(unavailEff.privacyOn)

        // Late UNAVAILABLE clears active portrait state
        val (lateUnavail, lateEff) = pending.onHostStatus(
            eligible = true,
            virtualState = VirtualDisplayState.UNAVAILABLE,
            privacyState = null,
        )
        assertTrue(lateUnavail.inPortrait)
        assertFalse(lateUnavail.active)
        assertNull(lateEff.virtualDisplayOn)
        assertNull(lateEff.privacyOn)
    }

    @Test
    fun ineligibleSessionsAndResolvingToPhoneClearPortraitAuto() {
        val (inelig, eff) = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = false,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = null,
            privacyState = null,
        )
        assertTrue(inelig.inPortrait)
        assertFalse(inelig.active)
        assertNull(eff.virtualDisplayOn)
        assertNull(eff.privacyOn)

        val pending = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = null,
            privacyState = null,
        ).first
        val resolvedPhone = pending.onIneligible()
        assertTrue(resolvedPhone.inPortrait)
        assertFalse(resolvedPhone.active)
        assertEquals(PhoneScreenMode.OFF, resolvedPhone.effectiveMatchMode(PhoneScreenMode.OFF))
        assertFalse(resolvedPhone.wantsVirtualOnConnect(baseVirtualWanted = false))
        assertFalse(resolvedPhone.wantsPrivacyOnConnect(basePrivacyWanted = false))
    }

    @Test
    fun manualUserOverridesInPortraitAreRespected() {
        val basePortrait = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        ).first

        // 1. User manually turns privacy OFF in portrait -> leaving portrait turns off VD without touching privacy
        val manualPrivOff = basePortrait.onManualPrivacy(on = false)
        assertTrue(manualPrivOff.active)
        assertTrue(manualPrivOff.ownsVirtualEnable)
        assertFalse(manualPrivOff.ownsPrivacyEnable)
        val (_, exitPrivOff) = manualPrivOff.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.OFF,
        )
        assertNull(exitPrivOff.privacyOn)
        assertEquals(false, exitPrivOff.virtualDisplayOn)

        // 2. User manually turns privacy ON -> leaving portrait keeps privacy & VD on while restoring resolution
        val manualPrivOn = manualPrivOff.onManualPrivacy(on = true)
        assertTrue(manualPrivOn.active)
        assertFalse(manualPrivOn.ownsVirtualEnable)
        assertTrue(manualPrivOn.ownsVirtualResolution)
        assertFalse(manualPrivOn.ownsPrivacyEnable)
        val (_, exitPrivOn) = manualPrivOn.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = true,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.ON,
        )
        assertNull(exitPrivOn.privacyOn)
        assertEquals(true, exitPrivOn.virtualDisplayOn)

        // 3. User manually turns virtual display OFF in portrait -> duplicate portrait check won't re-enable;
        //    rotating landscape -> portrait re-enables fresh.
        val manualVdOff = basePortrait.onManualVirtualDisplay(on = false, hasExplicitSize = false)
        assertTrue(manualVdOff.inPortrait)
        assertFalse(manualVdOff.active)
        val (dupCheck, dupEff) = manualVdOff.onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        )
        assertFalse(dupCheck.active)
        assertNull(dupEff.virtualDisplayOn)
        assertNull(dupEff.privacyOn)

        val (backLand, _) = manualVdOff.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        )
        val (reEntered, reEff) = backLand.onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = VirtualDisplayState.OFF,
            privacyState = PrivacyState.OFF,
        )
        assertTrue(reEntered.active)
        assertEquals(true, reEff.virtualDisplayOn)
        assertEquals(true, reEff.privacyOn)

        // 4. User picks custom resolution or explicit preset -> clears resolution ownership, preserves privacy restore
        val manualCustom = basePortrait.onManualVirtualDisplay(on = true, hasExplicitSize = true)
        assertTrue(manualCustom.active)
        assertFalse(manualCustom.ownsVirtualEnable)
        assertFalse(manualCustom.ownsVirtualResolution)
        assertTrue(manualCustom.ownsPrivacyEnable)
        assertEquals(PhoneScreenMode.OFF, manualCustom.effectiveMatchMode(PhoneScreenMode.OFF))

        val manualRes = basePortrait.onManualVirtualResolution()
        assertTrue(manualRes.active)
        assertFalse(manualRes.ownsVirtualEnable)
        assertFalse(manualRes.ownsVirtualResolution)
        assertTrue(manualRes.ownsPrivacyEnable)

        val manualMatch = basePortrait.onManualMatchScreenMode(activate = true)
        assertTrue(manualMatch.active)
        assertFalse(manualMatch.ownsVirtualEnable)
        assertFalse(manualMatch.ownsVirtualResolution)
        assertTrue(manualMatch.ownsPrivacyEnable)
        val (_, exitAfterManualRes) = manualMatch.onOrientationChanged(
            portrait = false,
            eligible = true,
            currentVirtualActive = true,
            currentPrivacyActive = true,
            baseMatchMode = PhoneScreenMode.LANDSCAPE,
            virtualState = VirtualDisplayState.ON,
            privacyState = PrivacyState.ON,
        )
        assertNull(exitAfterManualRes.privacyOn)
        assertNull(exitAfterManualRes.virtualDisplayOn)
    }

    @Test
    fun cloudPrefsRefreshAndReconnectHelpersPreservePortraitIntent() {
        val startedPortrait = PortraitAutoState().onOrientationChanged(
            portrait = true,
            eligible = true,
            currentVirtualActive = false,
            currentPrivacyActive = false,
            baseMatchMode = PhoneScreenMode.OFF,
            virtualState = null,
            privacyState = null,
        ).first

        val refreshed = startedPortrait.onCloudPrefsRefreshed(
            baseVirtualActive = true,
            basePrivacyActive = false,
            baseMatchMode = PhoneScreenMode.LANDSCAPE,
        )
        assertTrue(refreshed.active)
        assertFalse(refreshed.ownsVirtualEnable)
        assertTrue(refreshed.ownsVirtualResolution)
        assertTrue(refreshed.ownsPrivacyEnable)
        assertTrue(refreshed.restoreVirtualActive)
        assertFalse(refreshed.restorePrivacyActive)
        assertEquals(PhoneScreenMode.PORTRAIT, refreshed.effectiveMatchMode(PhoneScreenMode.LANDSCAPE))
        assertTrue(refreshed.wantsVirtualOnConnect(baseVirtualWanted = true))
        assertTrue(refreshed.wantsPrivacyOnConnect(basePrivacyWanted = false))

        // On reconnect after user manually turned off privacy
        val afterManualPrivOff = refreshed.onManualPrivacy(on = false)
        assertTrue(afterManualPrivOff.wantsVirtualOnConnect(baseVirtualWanted = false))
        assertFalse(afterManualPrivOff.wantsPrivacyOnConnect(basePrivacyWanted = false))
    }

    @Test
    fun manualOffAndFailureClearPortraitReconnectIntent() {
        val portrait = PortraitAutoState().onOrientationChanged(
            true, true, true, true, PhoneScreenMode.OFF, VirtualDisplayState.ON, PrivacyState.ON
        ).first
        assertFalse(PrivacyState.STARTING.confirmed)
        assertTrue(PrivacyState.SCREEN_ONLY.confirmed)
        assertFalse(portrait.onManualPrivacy(false).wantsPrivacyOnConnect(false))
        val failed = portrait.onHostStatus(true, VirtualDisplayState.ON, PrivacyState.FAILED).first
        assertFalse(failed.wantsPrivacyOnConnect(false))
    }
}
