# Play an emulator game with your PC controls

AetherDeck runs the game in an installed Windows emulator. The phone receives the stream and sends touch input. The emulator keeps its own keyboard mapping. AetherDeck maps the phone controls to the same in-game touch targets. Your account, game saves and purchases stay with the game and its provider.

For example, if **Space** jumps on your PC, bind **A** to the game's jump button and use **Space** as the key label. Tapping that phone control presses the jump button at its game position. AetherDeck never sends a literal space to a text field. It does not edit a standalone copy of the game installed on the phone.

## Choose a game

Use the Windows and Android programs from the same 0.2.1 bundle. Keep all the Windows files together. Start **aether-host-ui.exe**. Choose either route below.

| If you have | Do this |
|---|---|
| A running game and an exported mapping | Choose the emulator window. In **Game controls**, open **Phone controls only** and select **Free Fire** or your saved package. For another title, choose **New game profile** and enter its Android package ID. Choose Direct touch for an empty profile. Then choose **Import CFG**. |
| A game to install or launch | Choose **Android apps**. Use **Open BlueStacks** for a standard installation or start a compatible emulator yourself. Follow the local connection steps below. Selecting an app also selects its AetherDeck profile. |

The Free Fire shortcut selects the package ID **com.dts.freefireth**. It contains no assumed coordinates. Confirm the ID for the installed edition. Use the app library for other packages or regional editions. Each package has a separate profile.

## Connect the emulator

1. Use an emulator and game that permit this setup. For app management, enable Android Debug Bridge (ADB) in that emulator's settings. Keep the connection local to the PC. AetherDeck does not change debugging or network settings.
2. Choose **Android apps → Choose ADB**. Pick a trusted **adb.exe** from Android SDK Platform Tools or **HD-Adb.exe** from BlueStacks. Review the exact path.
3. Choose the authorized emulator from the list. If it is missing, enter the ADB port shown in that emulator's settings and choose **Connect**. Confirm the loopback address, approve any connection prompt in your own emulator and choose **Refresh**. AetherDeck never searches a port range.
4. Choose the exact serial. Search for a package, then choose **Launch and select**. If you already opened a game, choose **Use running app**. Return to the picker, refresh if needed and select the matching visible window. Check the process and emulator instance in case more than one is running.

### Add apps

* **Open Play Store** opens Google Play inside an emulator with Play Store support. Complete sign-in and installation there, then refresh the library. This needs the emulator's normal internet access.
* **Install APK** accepts one standalone APK from a local drive. Check its source, filename and emulator serial before confirming. Android performs its own package and signature checks. Existing apps are protected against replacement. Use the original installer or store to update them.
* Split APK sets, XAPK, APKM and app bundles require their own supported installer. Some apps need a particular ABI, Android version, hardware feature, device certification or emulator policy. Installation and game access cannot be guaranteed. No compatibility or anti-cheat restrictions are bypassed.

## Bring over your controls

1. In the emulator's control editor, export your preferred scheme to a local file if the emulator supports that option. The PC companion reads a supported JSON **.cfg** or **.json** export, including UTF-8 and BOM-marked UTF-16. It never searches protected emulator files.
2. Choose **Import CFG**. Select the scheme, review the target and skipped counts, and verify the game selection. One movement D-pad and up to eight tap or TapSpot controls are mapped in export order. Unsupported actions, disabled entries and excess controls are skipped. There is no macro, rapid-fire, script or mouse-aim execution. An opaque file or unsupported scheme needs the manual route.
3. Choose **Edit controls** for the manual route or to adjust an import. Select **Pick** beside a control and click the corresponding point in the game preview. If the preview is unavailable, enter X and Y as percentages measured from the top left. Enter a PC key label, up to 12 printable ASCII characters. A blank label uses the controller name. **Clear** hides a control in a mapped layout.
4. Check the phone layout, size, opacity and stick deadzone. Choose **Save profile**. Profiles are local to the Windows account in **%LOCALAPPDATA%\AetherDeck\Profiles**. They contain package IDs, targets, labels and layout settings. Avoid including secrets in labels.
5. Select **PC touch** for the foreground Windows window. If the emulator requires true multi-touch, use the app library to select it, then open **PC touch → In-guest touch through ADB**. This uses the supplied session helper and checks the foreground package and guest display size. Prefer a fullscreen game without sidebars or letterboxing. Guest input depends on the emulator allowing it. If the display cannot be measured or the aspect ratios differ by more than 2%, switch to PC touch or fix the window.
6. Choose **Pair handheld**, review permissions and scan the QR with the phone. Compare both codes before confirming. For PC touch, bring the game to the foreground within 15 seconds. Test movement and one action outside competitive play first.

## Verify live sync

The host terminal prints **Handheld applied PC controls, revision N** after the phone acknowledges the layout. On the phone, tap the top handle, then tap the status pill. Check the package and revision in the editor.

Save another revision on the PC to update the same session. Release active touches while editing and bring the game back to the foreground before playing. The phone cancels held contacts before applying a new revision. The editor's **Phone layout** and **Restore PC layout** actions affect only this session. New PC revisions supersede phone edits. Choose **Phone controls only** before pairing to keep the PC out of layout management.

Changes made directly inside BlueStacks require a fresh export and import. Only changes saved in AetherDeck sync live. If the game, emulator HUD or aspect ratio changes, revisit the preview. To change games, stop with **Ctrl+C**, select the next game, then pair again. After use, turn off emulator debugging if you no longer need it.
