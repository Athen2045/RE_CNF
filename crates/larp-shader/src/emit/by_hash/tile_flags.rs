// The entries of `by_hash::TILE_FLAGS`: data only, read by the code there (which says what an
// entry means); not part of the translator's identity (`crate::sources`): each program's cache
// key takes what applies to it (`crate::emit::rules_for`).
&[
    0x9991_e29f_eaa2_6e3e, // CS_ShadowTileClassify
    0x6735_3810_417f_6c19, // CS_CalcRTClassificationListCounts
    0x4e9b_58cc_637d_9272, // CS_WriteRTClassificationResults
    0xeae3_498e_6553_afa8, // CS_CalcRasterClassificationListCounts
    0xb8f3_f797_9d6b_bc50, // CS_WriteRasterClassificationResults (replaced by hand; for a run without)
]
