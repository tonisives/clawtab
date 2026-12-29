import { createContext } from "react";

// Native sheets measure positions from their own top edge, not the window's.
export const SheetHeight = createContext<number | undefined>(undefined);
