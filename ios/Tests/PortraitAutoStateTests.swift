import XCTest
@testable import Airhand

final class PortraitAutoStateTests: XCTestCase {
    func testPortraitPresetPrivacy() {
        XCTAssertTrue(VirtualDisplayRes.needsPortraitPrivacy(width: 1440, height: 3468, overrideOn: nil, state: nil))
        XCTAssertTrue(VirtualDisplayRes.needsPortraitPrivacy(width: 1080, height: 1920, overrideOn: nil, state: .off))
        XCTAssertFalse(VirtualDisplayRes.needsPortraitPrivacy(width: 1920, height: 1080, overrideOn: nil, state: .off))
        XCTAssertFalse(VirtualDisplayRes.needsPortraitPrivacy(width: 1080, height: 1920, overrideOn: false, state: .off))
        for state in [PrivacyState.notAllowed, .unavailable, .on, .starting, .screenOnly] {
            XCTAssertFalse(VirtualDisplayRes.needsPortraitPrivacy(width: 1080, height: 1920, overrideOn: nil, state: state))
        }
    }

    func testDefaultDesktopKeepsPrivacyWhenRotated() {
        var state = PortraitAutoState()

        let (entered, enterEff) = state.onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .off,
            privacyState: .off
        )
        state = entered

        XCTAssertTrue(state.inPortrait)
        XCTAssertTrue(state.active)
        XCTAssertTrue(state.ownsVirtualEnable)
        XCTAssertTrue(state.ownsVirtualResolution)
        XCTAssertTrue(state.ownsPrivacyEnable)
        XCTAssertEqual(state.effectiveMatchMode(base: .off), .portrait)
        XCTAssertEqual(enterEff.virtualDisplayOn, true)
        XCTAssertEqual(enterEff.privacyOn, true)

        let (exited, exitEff) = state.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: true,
            baseMatchMode: .off,
            virtualState: .on,
            privacyState: .on
        )

        XCTAssertFalse(exited.inPortrait)
        XCTAssertFalse(exited.active)
        XCTAssertEqual(exited.effectiveMatchMode(base: .off), .off)
        XCTAssertNil(exitEff.privacyOn)
        XCTAssertEqual(exitEff.virtualDisplayOn, true)
    }

    func testExistingVirtualDisplayRestoresBaseResolutionAndKeepsVirtualOn() {
        for baseMode in [PhoneScreenMode.landscape, .off] {
            let (entered, enterEff) = PortraitAutoState().onOrientationChanged(
                portrait: true,
                eligible: true,
                currentVirtualActive: true,
                currentPrivacyActive: false,
                baseMatchMode: baseMode,
                virtualState: .on,
                privacyState: .off
            )

            XCTAssertTrue(entered.active)
            XCTAssertFalse(entered.ownsVirtualEnable)
            XCTAssertTrue(entered.ownsVirtualResolution)
            XCTAssertTrue(entered.ownsPrivacyEnable)
            XCTAssertEqual(entered.effectiveMatchMode(base: baseMode), .portrait)
            XCTAssertEqual(enterEff.virtualDisplayOn, true)
            XCTAssertEqual(enterEff.privacyOn, true)

            let (exited, exitEff) = entered.onOrientationChanged(
                portrait: false,
                eligible: true,
                currentVirtualActive: true,
                currentPrivacyActive: true,
                baseMatchMode: baseMode,
                virtualState: .on,
                privacyState: .on
            )

            XCTAssertFalse(exited.active)
            XCTAssertEqual(exited.effectiveMatchMode(base: baseMode), baseMode)
            XCTAssertNil(exitEff.privacyOn)
            XCTAssertEqual(exitEff.virtualDisplayOn, true)
        }
    }

    func testExistingPrivacyAlreadyOnOnlySwitchesAndRestoresResolution() {
        let (entered, enterEff) = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: true,
            baseMatchMode: .landscape,
            virtualState: .on,
            privacyState: .on
        )

        XCTAssertTrue(entered.active)
        XCTAssertFalse(entered.ownsVirtualEnable)
        XCTAssertTrue(entered.ownsVirtualResolution)
        XCTAssertFalse(entered.ownsPrivacyEnable)
        XCTAssertEqual(enterEff.virtualDisplayOn, true)
        XCTAssertNil(enterEff.privacyOn)

        let (exited, exitEff) = entered.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: true,
            baseMatchMode: .landscape,
            virtualState: .on,
            privacyState: .on
        )

        XCTAssertFalse(exited.active)
        XCTAssertNil(exitEff.privacyOn)
        XCTAssertEqual(exitEff.virtualDisplayOn, true)
    }

    func testExistingPortraitPresetOnlyTogglesPrivacyWithoutExtraVirtualCommand() {
        let (entered, enterEff) = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: false,
            baseMatchMode: .portrait,
            virtualState: .on,
            privacyState: .off
        )

        XCTAssertTrue(entered.active)
        XCTAssertFalse(entered.ownsVirtualEnable)
        XCTAssertFalse(entered.ownsVirtualResolution)
        XCTAssertTrue(entered.ownsPrivacyEnable)
        XCTAssertNil(enterEff.virtualDisplayOn)
        XCTAssertEqual(enterEff.privacyOn, true)

        let (exited, exitEff) = entered.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: true,
            baseMatchMode: .portrait,
            virtualState: .on,
            privacyState: .on
        )

        XCTAssertFalse(exited.active)
        XCTAssertNil(exitEff.privacyOn)
        XCTAssertNil(exitEff.virtualDisplayOn)
    }

    func testStartupRaceConnectPreparedSuppressesDuplicateHostOffCommands() {
        var state = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: nil,
            privacyState: nil
        ).0

        XCTAssertTrue(state.pendingVirtualSync)
        XCTAssertTrue(state.pendingPrivacySync)
        XCTAssertTrue(state.wantsVirtualOnConnect(baseVirtualWanted: false))
        XCTAssertTrue(state.wantsPrivacyOnConnect(basePrivacyWanted: false))

        state = state.onConnectPrepared(sentVirtual: true, sentPrivacy: true)
        XCTAssertFalse(state.pendingVirtualSync)
        XCTAssertFalse(state.pendingPrivacySync)

        let (afterPrivOff, eff1) = state.onHostStatus(
            eligible: true,
            virtualState: nil,
            privacyState: .off
        )
        XCTAssertNil(eff1.virtualDisplayOn)
        XCTAssertNil(eff1.privacyOn)

        let (afterVdOff, eff2) = afterPrivOff.onHostStatus(
            eligible: true,
            virtualState: .off,
            privacyState: .off
        )
        XCTAssertNil(eff2.virtualDisplayOn)
        XCTAssertNil(eff2.privacyOn)
        XCTAssertTrue(afterVdOff.active)
    }

    func testLatePortraitRotationPendingWaitsForBothHostStatusesInEitherOrder() {
        let pending = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: nil,
            privacyState: nil
        ).0

        let (s1, eff1) = pending.onHostStatus(
            eligible: true,
            virtualState: nil,
            privacyState: .off
        )
        XCTAssertNil(eff1.virtualDisplayOn)
        XCTAssertNil(eff1.privacyOn)
        XCTAssertTrue(s1.pendingVirtualSync)
        XCTAssertTrue(s1.pendingPrivacySync)

        let (s2, eff2) = s1.onHostStatus(
            eligible: true,
            virtualState: .off,
            privacyState: .off
        )
        XCTAssertEqual(eff2.virtualDisplayOn, true)
        XCTAssertEqual(eff2.privacyOn, true)
        XCTAssertFalse(s2.pendingVirtualSync)
        XCTAssertFalse(s2.pendingPrivacySync)

        let (r1, rev1) = pending.onHostStatus(
            eligible: true,
            virtualState: .off,
            privacyState: nil
        )
        XCTAssertEqual(rev1.virtualDisplayOn, true)
        XCTAssertNil(rev1.privacyOn)
        XCTAssertFalse(r1.pendingVirtualSync)
        XCTAssertTrue(r1.pendingPrivacySync)

        let (r2, rev2) = r1.onHostStatus(
            eligible: true,
            virtualState: .starting,
            privacyState: .off
        )
        XCTAssertNil(rev2.virtualDisplayOn)
        XCTAssertEqual(rev2.privacyOn, true)
        XCTAssertFalse(r2.pendingPrivacySync)
    }

    func testGracefulDegradationWhenPrivacyNotAllowedOrVirtualUnavailable() {
        let (noPriv, enterEff) = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .off,
            privacyState: .notAllowed
        )
        XCTAssertTrue(noPriv.active)
        XCTAssertTrue(noPriv.ownsVirtualEnable)
        XCTAssertTrue(noPriv.ownsVirtualResolution)
        XCTAssertFalse(noPriv.ownsPrivacyEnable)
        XCTAssertEqual(enterEff.virtualDisplayOn, true)
        XCTAssertNil(enterEff.privacyOn)

        let (_, exitEff) = noPriv.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .on,
            privacyState: .notAllowed
        )
        XCTAssertNil(exitEff.privacyOn)
        XCTAssertEqual(exitEff.virtualDisplayOn, false)

        let pending = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: nil,
            privacyState: nil
        ).0
        let (degraded, degEff) = pending.onHostStatus(
            eligible: true,
            virtualState: .off,
            privacyState: .notAllowed
        )
        XCTAssertTrue(degraded.active)
        XCTAssertFalse(degraded.ownsPrivacyEnable)
        XCTAssertEqual(degEff.virtualDisplayOn, true)
        XCTAssertNil(degEff.privacyOn)

        let (unavail, unavailEff) = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .unavailable,
            privacyState: .unavailable
        )
        XCTAssertTrue(unavail.inPortrait)
        XCTAssertFalse(unavail.active)
        XCTAssertNil(unavailEff.virtualDisplayOn)
        XCTAssertNil(unavailEff.privacyOn)

        let (lateUnavail, lateEff) = pending.onHostStatus(
            eligible: true,
            virtualState: .unavailable,
            privacyState: nil
        )
        XCTAssertTrue(lateUnavail.inPortrait)
        XCTAssertFalse(lateUnavail.active)
        XCTAssertNil(lateEff.virtualDisplayOn)
        XCTAssertNil(lateEff.privacyOn)
    }

    func testIneligibleSessionsAndResolvingToPhoneClearPortraitAuto() {
        let (inelig, eff) = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: false,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: nil,
            privacyState: nil
        )
        XCTAssertTrue(inelig.inPortrait)
        XCTAssertFalse(inelig.active)
        XCTAssertNil(eff.virtualDisplayOn)
        XCTAssertNil(eff.privacyOn)

        let pending = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: nil,
            privacyState: nil
        ).0
        let resolvedPhone = pending.onIneligible()
        XCTAssertTrue(resolvedPhone.inPortrait)
        XCTAssertFalse(resolvedPhone.active)
        XCTAssertEqual(resolvedPhone.effectiveMatchMode(base: .off), .off)
        XCTAssertFalse(resolvedPhone.wantsVirtualOnConnect(baseVirtualWanted: false))
        XCTAssertFalse(resolvedPhone.wantsPrivacyOnConnect(basePrivacyWanted: false))
    }

    func testManualUserOverridesInPortraitAreRespected() {
        let basePortrait = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .off,
            privacyState: .off
        ).0

        let manualPrivOff = basePortrait.onManualPrivacy(on: false)
        XCTAssertTrue(manualPrivOff.active)
        XCTAssertTrue(manualPrivOff.ownsVirtualEnable)
        XCTAssertFalse(manualPrivOff.ownsPrivacyEnable)
        let (_, exitPrivOff) = manualPrivOff.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .on,
            privacyState: .off
        )
        XCTAssertNil(exitPrivOff.privacyOn)
        XCTAssertEqual(exitPrivOff.virtualDisplayOn, false)

        let manualPrivOn = manualPrivOff.onManualPrivacy(on: true)
        XCTAssertTrue(manualPrivOn.active)
        XCTAssertFalse(manualPrivOn.ownsVirtualEnable)
        XCTAssertTrue(manualPrivOn.ownsVirtualResolution)
        XCTAssertFalse(manualPrivOn.ownsPrivacyEnable)
        let (_, exitPrivOn) = manualPrivOn.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: true,
            baseMatchMode: .off,
            virtualState: .on,
            privacyState: .on
        )
        XCTAssertNil(exitPrivOn.privacyOn)
        XCTAssertEqual(exitPrivOn.virtualDisplayOn, true)

        let manualVdOff = basePortrait.onManualVirtualDisplay(on: false, hasExplicitSize: false)
        XCTAssertTrue(manualVdOff.inPortrait)
        XCTAssertFalse(manualVdOff.active)
        let (dupCheck, dupEff) = manualVdOff.onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .off,
            privacyState: .off
        )
        XCTAssertFalse(dupCheck.active)
        XCTAssertNil(dupEff.virtualDisplayOn)
        XCTAssertNil(dupEff.privacyOn)

        let (backLand, _) = manualVdOff.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .off,
            privacyState: .off
        )
        let (reEntered, reEff) = backLand.onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: .off,
            privacyState: .off
        )
        XCTAssertTrue(reEntered.active)
        XCTAssertEqual(reEff.virtualDisplayOn, true)
        XCTAssertEqual(reEff.privacyOn, true)

        let manualCustom = basePortrait.onManualVirtualDisplay(on: true, hasExplicitSize: true)
        XCTAssertTrue(manualCustom.active)
        XCTAssertFalse(manualCustom.ownsVirtualEnable)
        XCTAssertFalse(manualCustom.ownsVirtualResolution)
        XCTAssertTrue(manualCustom.ownsPrivacyEnable)
        XCTAssertEqual(manualCustom.effectiveMatchMode(base: .off), .off)

        let manualRes = basePortrait.onManualVirtualResolution()
        XCTAssertTrue(manualRes.active)
        XCTAssertFalse(manualRes.ownsVirtualEnable)
        XCTAssertFalse(manualRes.ownsVirtualResolution)
        XCTAssertTrue(manualRes.ownsPrivacyEnable)

        let manualMatch = basePortrait.onManualMatchScreenMode(activate: true)
        XCTAssertTrue(manualMatch.active)
        XCTAssertFalse(manualMatch.ownsVirtualEnable)
        XCTAssertFalse(manualMatch.ownsVirtualResolution)
        XCTAssertTrue(manualMatch.ownsPrivacyEnable)
        let (_, exitAfterManualRes) = manualMatch.onOrientationChanged(
            portrait: false,
            eligible: true,
            currentVirtualActive: true,
            currentPrivacyActive: true,
            baseMatchMode: .landscape,
            virtualState: .on,
            privacyState: .on
        )
        XCTAssertNil(exitAfterManualRes.privacyOn)
        XCTAssertNil(exitAfterManualRes.virtualDisplayOn)
    }

    func testCloudPrefsRefreshAndReconnectHelpersPreservePortraitIntent() {
        let startedPortrait = PortraitAutoState().onOrientationChanged(
            portrait: true,
            eligible: true,
            currentVirtualActive: false,
            currentPrivacyActive: false,
            baseMatchMode: .off,
            virtualState: nil,
            privacyState: nil
        ).0

        let refreshed = startedPortrait.onCloudPrefsRefreshed(
            baseVirtualActive: true,
            basePrivacyActive: false,
            baseMatchMode: .landscape
        )
        XCTAssertTrue(refreshed.active)
        XCTAssertFalse(refreshed.ownsVirtualEnable)
        XCTAssertTrue(refreshed.ownsVirtualResolution)
        XCTAssertTrue(refreshed.ownsPrivacyEnable)
        XCTAssertTrue(refreshed.restoreVirtualActive)
        XCTAssertFalse(refreshed.restorePrivacyActive)
        XCTAssertEqual(refreshed.effectiveMatchMode(base: .landscape), .portrait)
        XCTAssertTrue(refreshed.wantsVirtualOnConnect(baseVirtualWanted: true))
        XCTAssertTrue(refreshed.wantsPrivacyOnConnect(basePrivacyWanted: false))

        let afterManualPrivOff = refreshed.onManualPrivacy(on: false)
        XCTAssertTrue(afterManualPrivOff.wantsVirtualOnConnect(baseVirtualWanted: false))
        XCTAssertFalse(afterManualPrivOff.wantsPrivacyOnConnect(basePrivacyWanted: false))
    }

    func testManualOffAndFailureClearPortraitReconnectIntent() {
        let portrait = PortraitAutoState().onOrientationChanged(
            portrait: true, eligible: true, currentVirtualActive: true, currentPrivacyActive: true,
            baseMatchMode: .off, virtualState: .on, privacyState: .on
        ).0
        XCTAssertFalse(PrivacyState.starting.protected)
        XCTAssertTrue(PrivacyState.screenOnly.protected)
        XCTAssertFalse(portrait.onManualPrivacy(on: false).wantsPrivacyOnConnect(basePrivacyWanted: false))
        let failed = portrait.onHostStatus(eligible: true, virtualState: .on, privacyState: .failed).0
        XCTAssertFalse(failed.wantsPrivacyOnConnect(basePrivacyWanted: false))
    }
}
