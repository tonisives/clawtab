import type { ComponentRef } from "react";
import { useCallback, useContext, useEffect, useRef, useState } from "react";
import { AppState, Dimensions, Keyboard, Platform, type KeyboardEvent, type KeyboardMetrics, type View, useWindowDimensions } from "react-native";

import { useSafeAreaInsets } from "react-native-safe-area-context";
import { remainingSafeArea } from "../lib/remainingSafeArea";
import { SheetHeight } from "../lib/sheetHeight";

// Lift the host by the part of the keyboard that covers it. Answer buttons or
// call controls below the host already take up some of the keyboard's height.
export function useMessageKeyboard() {
  const host = useRef<ComponentRef<typeof View>>(null);
  const insets = useSafeAreaInsets();
  const { width, height: windowHeight } = useWindowDimensions();
  const [safeAreaInsets, setSafeAreaInsets] = useState({ left: 0, right: 0, bottom: 0 });
  const screenHeight = useContext(SheetHeight) ?? windowHeight;
  const spaceBelow = useRef(0);
  const keyboardFrame = useRef<KeyboardMetrics | null>(null);
  const [overlap, setOverlap] = useState(0);
  const measure = useCallback(() => {
    const frame = keyboardFrame.current;
    host.current?.measureInWindow((x, y, hostWidth, height) => {
      setSafeAreaInsets(remainingSafeArea({ x, y, width: hostWidth, height }, { width, height: windowHeight }, insets));
      // A hidden host measures as zero.
      if (height > 0) spaceBelow.current = Math.max(0, screenHeight - y - height);
      if (keyboardFrame.current === frame) setOverlap(frame === null ? 0 : Math.max(0, frame.height - spaceBelow.current));
    });
  }, [width, windowHeight, insets.left, insets.right, insets.bottom, screenHeight]);
  useEffect(measure, [measure]);
  useEffect(() => {
    if (Platform.OS !== "ios") return;
    const reset = (event?: KeyboardEvent) => {
      if (event) Keyboard.scheduleLayoutAnimation(event);
      keyboardFrame.current = null; setOverlap(0);
    };
    const apply = (frame: KeyboardMetrics) => {
      const { screenY, height } = frame;
      if (height <= 0 || screenY >= Dimensions.get("screen").height) { reset(); return; }
      keyboardFrame.current = frame;
      setOverlap(Math.max(0, height - spaceBelow.current));
      measure();
    };
    const change = (event: KeyboardEvent) => {
      Keyboard.scheduleLayoutAnimation(event);
      apply(event.endCoordinates);
    };
    const subscriptions = [
      Keyboard.addListener("keyboardWillShow", change),
      Keyboard.addListener("keyboardWillChangeFrame", change),
      Keyboard.addListener("keyboardDidShow", change),
      // The keyboard can shrink while it opens; its last frame is the one on screen.
      Keyboard.addListener("keyboardDidChangeFrame", event => apply(event.endCoordinates)),
      Keyboard.addListener("keyboardWillHide", reset),
      Keyboard.addListener("keyboardDidHide", reset),
      AppState.addEventListener("change", state => { if (state === "background" || !Keyboard.isVisible()) reset(); }),
    ];
    // These metrics are from the last time the keyboard opened, so newer frames win.
    const current = Keyboard.metrics();
    if (current && !keyboardFrame.current) apply(current);
    return () => subscriptions.forEach(subscription => subscription.remove());
  }, [measure]);
  return { host, overlap, horizontalInsets: safeAreaInsets, safeAreaInsets, onLayout: measure };
}
