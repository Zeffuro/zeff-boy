use super::*;

#[derive(Clone, Copy)]
enum Intensity {
    Shadow,
    Normal,
    Highlight,
}

impl VdpMemory {
    #[cfg(test)]
    pub(crate) fn composite_opacity_contract(digest: &mut sha2::Sha256) {
        use sha2::Digest;
        let memory = Self::default();
        let registers = VdpRegisterPipeline::bootstrap_mode5();
        for (shadow, background, high, sprite_color, palette, sprite_high, expected) in [
            (false, 0, false, 0, 0, false, false),
            (false, 1, false, 0, 0, false, true),
            (false, 0, false, 1, 0, false, true),
            (false, 1, true, 2, 0, false, true),
            (true, 0, false, 14, 3, true, false),
            (true, 1, false, 14, 3, true, true),
            (true, 0, true, 14, 3, true, false),
            (true, 0, false, 15, 3, true, false),
            (true, 1, false, 15, 3, true, true),
            (true, 0, false, 14, 0, true, true),
        ] {
            let prepare = || BackgroundPixel {
                selected: VdpPixel {
                    color: background,
                    palette: 0,
                    priority: high,
                },
                high_priority: high,
                shadow_highlight: shadow,
            };
            let sprite = (sprite_color != 0).then_some(VdpPixel {
                color: sprite_color,
                palette,
                priority: sprite_high,
            });
            let old = memory
                .composite_color(&registers, prepare(), sprite)
                .unwrap();
            let mut opaque = !expected;
            let color = memory
                .composite_color_with_opacity::<true>(
                    &registers,
                    prepare(),
                    sprite,
                    Some(&mut opaque),
                )
                .unwrap();
            assert_eq!(color, old);
            assert_eq!(opaque, expected);
            if shadow && background == 0 && high && sprite_color == 14 {
                assert_eq!(color, 0x0777);
                assert!(!opaque);
            }
            digest.update(color.to_le_bytes());
            digest.update([u8::from(opaque)]);
        }
        Self::raster_opacity_contract(digest);
    }

    pub(super) fn composite_color(
        &self,
        registers: &VdpRegisterPipeline,
        background: BackgroundPixel,
        sprite: Option<VdpPixel>,
    ) -> Result<u16, VdpRenderError> {
        self.composite_color_checked::<true>(registers, background, sprite)
    }

    pub(super) fn composite_color_checked<const CHECK: bool>(
        &self,
        registers: &VdpRegisterPipeline,
        background: BackgroundPixel,
        sprite: Option<VdpPixel>,
    ) -> Result<u16, VdpRenderError> {
        self.composite_color_with_opacity::<CHECK>(registers, background, sprite, None)
    }

    pub(super) fn composite_color_with_opacity<const CHECK: bool>(
        &self,
        registers: &VdpRegisterPipeline,
        background: BackgroundPixel,
        sprite: Option<VdpPixel>,
        opacity: Option<&mut bool>,
    ) -> Result<u16, VdpRenderError> {
        let visible = sprite.filter(|sprite| {
            sprite.priority || background.selected.is_transparent() || !background.selected.priority
        });
        if !background.shadow_highlight {
            let selected = visible.unwrap_or(background.selected);
            if let Some(opacity) = opacity {
                *opacity = !selected.is_transparent();
            }
            return self.pixel_color::<CHECK>(registers, selected);
        }
        let mut selected = background.selected;
        let mut intensity = if background.high_priority {
            Intensity::Normal
        } else {
            Intensity::Shadow
        };
        if let Some(sprite) = visible {
            if sprite.palette == INTENSITY_OPERATOR_PALETTE && sprite.color == HIGHLIGHT_OPERATOR {
                intensity = if background.high_priority {
                    Intensity::Highlight
                } else {
                    Intensity::Normal
                };
            } else if sprite.palette == INTENSITY_OPERATOR_PALETTE
                && sprite.color == SHADOW_OPERATOR
            {
                intensity = Intensity::Shadow;
            } else {
                selected = sprite;
                if sprite.priority || sprite.color == HIGHLIGHT_OPERATOR {
                    intensity = Intensity::Normal;
                }
            }
        }
        if let Some(opacity) = opacity {
            *opacity = !selected.is_transparent();
        }
        let color = self.pixel_color::<CHECK>(registers, selected)?;
        Ok(match intensity {
            Intensity::Shadow => (color >> 1) & SHADOW_COLOR_MASK,
            Intensity::Normal => color,
            Intensity::Highlight => ((color >> 1) & SHADOW_COLOR_MASK) + HIGHLIGHT_COLOR_OFFSET,
        })
    }

    fn pixel_color<const CHECK: bool>(
        &self,
        registers: &VdpRegisterPipeline,
        selected: VdpPixel,
    ) -> Result<u16, VdpRenderError> {
        let index = if selected.is_transparent() {
            usize::from(published_register(registers, BACKDROP_REGISTER)? & BACKDROP_COLOR_MASK)
        } else {
            usize::from(selected.palette) * PALETTE_COLORS + usize::from(selected.color)
        };
        self.render_cram::<CHECK>(index)
    }
}
