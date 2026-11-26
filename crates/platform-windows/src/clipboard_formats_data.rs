//! Standard clipboard format identifiers fixed by Windows (`WinUser.h`): a reference table, not
//! configuration.

/// Standard Win32 clipboard format constants.
pub mod cf {
    pub const TEXT: u32 = 1;
    pub const BITMAP: u32 = 2;
    pub const METAFILEPICT: u32 = 3;
    pub const SYLK: u32 = 4;
    pub const DIF: u32 = 5;
    pub const TIFF: u32 = 6;
    pub const OEMTEXT: u32 = 7;
    pub const DIB: u32 = 8;
    pub const PALETTE: u32 = 9;
    pub const PENDATA: u32 = 10;
    pub const RIFF: u32 = 11;
    pub const WAVE: u32 = 12;
    pub const UNICODETEXT: u32 = 13;
    pub const ENHMETAFILE: u32 = 14;
    pub const HDROP: u32 = 15;
    pub const LOCALE: u32 = 16;
    pub const DIBV5: u32 = 17;

    pub const OWNERDISPLAY: u32 = 0x0080;
    pub const DSPTEXT: u32 = 0x0081;
    pub const DSPBITMAP: u32 = 0x0082;
    pub const DSPMETAFILEPICT: u32 = 0x0083;
    pub const DSPENHMETAFILE: u32 = 0x008E;

    pub const PRIVATE_FIRST: u32 = 0x0200;
    pub const PRIVATE_LAST: u32 = 0x02FF;
    pub const GDIOBJ_FIRST: u32 = 0x0300;
    pub const GDIOBJ_LAST: u32 = 0x03FF;

    /// Inclusive range of format identifiers returned by `RegisterClipboardFormatW`.
    pub const REGISTERED_FIRST: u32 = 0xC000;
    pub const REGISTERED_LAST: u32 = 0xFFFF;
}
