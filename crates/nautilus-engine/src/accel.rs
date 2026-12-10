//! A view's pixels as Chromium's GPU process composed them, with no
//! trip through system memory (macOS).
//!
//! A windowless browser made with `shared_texture_enabled` is not painted
//! through `on_paint`: CEF calls `on_accelerated_paint` with an
//! `IOSurface` that holds the frame. The surface is lent for the length
//! of the callback and goes back to Chromium's pool afterwards, so its
//! pixels are copied there and then, on the GPU, into a texture of the
//! window's own GL context ([`AccelFrame::paint`]). The shell is handed a
//! `PagePaint::Blit` that copies that texture into the window
//! ([`AccelFrame::blit`]): the page, the popup widget over it where
//! Chromium placed it, and the image of what the page drags, blended.
//!
//! The textures belong to the GL context of the window the view is in
//! ([`GlTarget`]). CEF's callback arrives from inside the message loop,
//! when another window's context may be the thread's current one, so every
//! GL call made outside the shell's own paint pass goes through
//! [`GlTarget::with`], which makes the view's context current for the
//! call and puts back the one it found.
//!
//! On other systems nothing here can be made: [`GlTarget::current`]
//! answers `None`, and every view paints through `on_paint`.

#[cfg(target_os = "macos")]
pub(crate) use mac::{AccelFrame, GlTarget};
#[cfg(not(target_os = "macos"))]
pub(crate) use other::{AccelFrame, GlTarget};

/// The image of what a page drags: premultiplied BGRA, `width` by
/// `height`, to be drawn with its top left at `at` in the view's pixels.
/// `serial` changes when the pixels do.
// Read only where the views' pixels are kept on the GPU.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct DragImage<'a> {
    pub bgra: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub at: (i32, i32),
    pub serial: u64,
}

/// Where a rectangle of a view lands in a blit's target, as the corners
/// `glBlitFramebuffer` takes: left, top, right, bottom in GL window
/// coordinates (origin at the bottom left). The view is drawn at its own
/// size from the target's top left, never stretched: a view not yet
/// repainted at a new size keeps its pixels' scale.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn placed(
    target_x: i32,
    target_top: i32,
    at: (i32, i32),
    size: (i32, i32),
) -> (i32, i32, i32, i32) {
    let left = target_x + at.0;
    let top = target_top - at.1;
    (left, top, left + size.0, top - size.1)
}

/// A rectangle of a view, `size` at `at` from the view's top left, in the
/// normalised device coordinates of a viewport `viewport` pixels large:
/// left, top, right, bottom.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn in_viewport(at: (i32, i32), size: (u32, u32), viewport: (i32, i32)) -> [f32; 4] {
    let (vw, vh) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
    let x = |px: f32| -1.0 + 2.0 * px / vw;
    let y = |px: f32| 1.0 - 2.0 * px / vh;
    [
        x(at.0 as f32),
        y(at.1 as f32),
        x(at.0 as f32 + size.0 as f32),
        y(at.1 as f32 + size.1 as f32),
    ]
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::rc::Rc;
    use std::sync::Arc;

    use osmena_engine::glow::{self, HasContext};
    use osmena_engine::{BlitFn, BlitRect};

    use super::{DragImage, in_viewport, placed};

    #[link(name = "OpenGL", kind = "framework")]
    unsafe extern "C" {
        fn CGLGetCurrentContext() -> *mut c_void;
        fn CGLSetCurrentContext(context: *mut c_void) -> i32;
        fn CGLRetainContext(context: *mut c_void) -> *mut c_void;
        fn CGLReleaseContext(context: *mut c_void);
        fn CGLTexImageIOSurface2D(
            context: *mut c_void,
            target: u32,
            internal_format: u32,
            width: i32,
            height: i32,
            format: u32,
            type_: u32,
            surface: *mut c_void,
            plane: u32,
        ) -> i32;
    }

    #[link(name = "IOSurface", kind = "framework")]
    unsafe extern "C" {
        fn IOSurfaceGetWidth(surface: *mut c_void) -> usize;
        fn IOSurfaceGetHeight(surface: *mut c_void) -> usize;
        fn IOSurfaceGetID(surface: *mut c_void) -> u32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRetain(object: *const c_void) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    /// How many of Chromium's surfaces a view keeps bound to textures.
    /// Chromium paints a view into a few surfaces in turn (three were
    /// seen), and binding one costs more than the copy out of it.
    const LENT_KEPT: usize = 4;

    /// The GL context of one window: where the textures of its views
    /// live. It holds the context, so a view that outlives its window (a
    /// browser closes on the message loop, later) still has somewhere to
    /// delete its textures.
    pub(crate) struct GlTarget {
        gl: Arc<glow::Context>,
        cgl: *mut c_void,
    }

    #[link(name = "Metal", kind = "framework")]
    unsafe extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut c_void;
    }

    /// Whether this Mac has a Metal device at all.
    fn metal_device_present() -> bool {
        // SAFETY: the call takes nothing and answers an object this
        // function owns, or null; the object is let go at once.
        unsafe {
            let device = MTLCreateSystemDefaultDevice();
            if device.is_null() {
                return false;
            }
            CFRelease(device.cast());
            true
        }
    }

    impl GlTarget {
        /// The target for the context that is current on this thread
        /// now, which `gl` must be the functions of.
        pub(crate) fn current(gl: Arc<glow::Context>) -> Option<Rc<GlTarget>> {
            // SAFETY: a plain query of the thread's state.
            let cgl = unsafe { CGLGetCurrentContext() };
            if cgl.is_null() {
                return None;
            }
            // Chromium's GPU process draws through Metal, and a view made
            // with shared textures cannot be painted any other way: on a
            // Mac with no Metal device (a virtual machine) that process
            // fails to start until Chromium ends the browser.
            if !metal_device_present() {
                log::warn!("no Metal device: the window's views are painted through memory");
                return None;
            }
            // SAFETY: the context is live, being current; the hold is
            // let go in `drop`.
            unsafe { CGLRetainContext(cgl) };
            Some(Rc::new(GlTarget { gl, cgl }))
        }

        /// Run `f` with this context current, and put back the one that
        /// was.
        fn with<R>(&self, f: impl FnOnce(&glow::Context) -> R) -> R {
            // SAFETY: this target holds the context, and both calls only
            // set the thread's current context.
            let before = unsafe { CGLGetCurrentContext() };
            if before != self.cgl {
                unsafe { CGLSetCurrentContext(self.cgl) };
            }
            let result = f(&self.gl);
            if before != self.cgl {
                unsafe { CGLSetCurrentContext(before) };
            }
            result
        }
    }

    impl Drop for GlTarget {
        fn drop(&mut self) {
            // SAFETY: the hold taken in `current`.
            unsafe { CGLReleaseContext(self.cgl) };
        }
    }

    /// One of Chromium's surfaces bound to a texture, with the
    /// framebuffer it is read through. The surface is held, so its id
    /// names the same pixels for as long as this lives.
    struct Lent {
        id: u32,
        surface: *mut c_void,
        size: (i32, i32),
        texture: glow::Texture,
        framebuffer: glow::Framebuffer,
    }

    impl Lent {
        /// Bind `surface`, `size` pixels, in the current context `cgl`.
        fn bind(
            gl: &glow::Context,
            cgl: *mut c_void,
            surface: *mut c_void,
            size: (i32, i32),
        ) -> Option<Lent> {
            // SAFETY: the context is current and `surface` is live; every
            // name made here is deleted here on failure, or in `delete`.
            unsafe {
                let texture = gl.create_texture().ok()?;
                gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(texture));
                let bound = CGLTexImageIOSurface2D(
                    cgl,
                    glow::TEXTURE_RECTANGLE,
                    glow::RGBA,
                    size.0,
                    size.1,
                    glow::BGRA,
                    glow::UNSIGNED_INT_8_8_8_8_REV,
                    surface,
                    0,
                );
                gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
                let framebuffer = match gl.create_framebuffer() {
                    Ok(framebuffer) if bound == 0 => framebuffer,
                    made => {
                        if let Ok(framebuffer) = made {
                            gl.delete_framebuffer(framebuffer);
                        }
                        gl.delete_texture(texture);
                        return None;
                    }
                };
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(
                    glow::READ_FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_RECTANGLE,
                    Some(texture),
                    0,
                );
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                CFRetain(surface);
                Some(Lent {
                    id: IOSurfaceGetID(surface),
                    surface,
                    size,
                    texture,
                    framebuffer,
                })
            }
        }

        fn delete(self, gl: &glow::Context) {
            // SAFETY: the context is current, the names are this
            // binding's own, and the hold is the one `bind` took.
            unsafe {
                gl.delete_framebuffer(self.framebuffer);
                gl.delete_texture(self.texture);
                CFRelease(self.surface);
            }
        }
    }

    /// A texture the size of what it holds, and the framebuffer it is
    /// read and written through.
    struct Layer {
        texture: glow::Texture,
        framebuffer: glow::Framebuffer,
        width: i32,
        height: i32,
    }

    impl Layer {
        /// An RGBA8 texture of `width` by `height` holding `bgra`, or
        /// nothing yet.
        fn make(gl: &glow::Context, width: i32, height: i32, bgra: Option<&[u8]>) -> Option<Layer> {
            // SAFETY: the context is current (`GlTarget::with`).
            unsafe {
                let texture = gl.create_texture().ok()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                for (name, value) in [
                    (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                    (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    width,
                    height,
                    0,
                    glow::BGRA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(bgra),
                );
                gl.bind_texture(glow::TEXTURE_2D, None);
                let Ok(framebuffer) = gl.create_framebuffer() else {
                    gl.delete_texture(texture);
                    return None;
                };
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(texture),
                    0,
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                Some(Layer {
                    texture,
                    framebuffer,
                    width,
                    height,
                })
            }
        }

        fn delete(self, gl: &glow::Context) {
            // SAFETY: the context is current, and the names are this
            // layer's own.
            unsafe {
                gl.delete_framebuffer(self.framebuffer);
                gl.delete_texture(self.texture);
            }
        }
    }

    /// Copy the pixels of `surface` into `layer`, made anew if it is
    /// missing or of another size, through the binding kept for the
    /// surface in `lent` or a new one. False when nothing was copied.
    fn copy_surface(
        gl: &glow::Context,
        cgl: *mut c_void,
        surface: *mut c_void,
        layer: &mut Option<Layer>,
        lent: &mut Vec<Lent>,
    ) -> bool {
        // SAFETY: CEF lends a live IOSurface for the callback this runs
        // in.
        let (size, id) = unsafe {
            (
                (
                    IOSurfaceGetWidth(surface) as i32,
                    IOSurfaceGetHeight(surface) as i32,
                ),
                IOSurfaceGetID(surface),
            )
        };
        if size.0 <= 0 || size.1 <= 0 {
            return false;
        }
        if layer.as_ref().is_some_and(|l| (l.width, l.height) != size)
            && let Some(old) = layer.take()
        {
            old.delete(gl);
        }
        // A binding of another size is of a surface Chromium has let go.
        while let Some(stale) = lent.iter().position(|l| l.size != size) {
            lent.remove(stale).delete(gl);
        }
        if layer.is_none() {
            *layer = Layer::make(gl, size.0, size.1, None);
        }
        let Some(layer) = layer.as_ref() else {
            return false;
        };
        // The binding used last is kept at the end.
        let from = match lent.iter().position(|l| l.id == id) {
            Some(at) => lent.remove(at),
            None => {
                let Some(bound) = Lent::bind(gl, cgl, surface, size) else {
                    return false;
                };
                if lent.len() >= LENT_KEPT {
                    lent.remove(0).delete(gl);
                }
                bound
            }
        };
        // SAFETY: the context is current, and the bindings are put back
        // to none.
        unsafe {
            // Binding the texture again is what shows this context the
            // surface's new pixels.
            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(from.texture));
            gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from.framebuffer));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(layer.framebuffer));
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(
                0,
                0,
                size.0,
                size.1,
                0,
                0,
                size.0,
                size.1,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            // The copy is handed to the GPU before the surface goes back
            // to Chromium.
            gl.flush();
        }
        lent.push(from);
        true
    }

    /// What draws the drag image: a quad over a rectangle of the
    /// viewport, blended as premultiplied pixels.
    #[derive(Clone, Copy)]
    struct DragProgram {
        program: glow::Program,
        vertices: glow::VertexArray,
        rect: Option<glow::UniformLocation>,
    }

    const DRAG_VERTEX: &str = "#version 330 core
uniform vec4 u_rect;
out vec2 v_uv;
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    v_uv = corner;
    gl_Position = vec4(mix(u_rect.xy, u_rect.zw, corner), 0.0, 1.0);
}";

    const DRAG_FRAGMENT: &str = "#version 330 core
uniform sampler2D u_image;
in vec2 v_uv;
out vec4 color;
void main() {
    color = texture(u_image, v_uv);
}";

    impl DragProgram {
        fn make(gl: &glow::Context) -> Option<DragProgram> {
            // SAFETY: the context is current.
            unsafe {
                let program = gl.create_program().ok()?;
                let mut shaders = Vec::new();
                for (kind, source) in [
                    (glow::VERTEX_SHADER, DRAG_VERTEX),
                    (glow::FRAGMENT_SHADER, DRAG_FRAGMENT),
                ] {
                    let shader = gl.create_shader(kind).ok()?;
                    gl.shader_source(shader, source);
                    gl.compile_shader(shader);
                    if !gl.get_shader_compile_status(shader) {
                        log::warn!(
                            "the drag image's shader did not compile: {}",
                            gl.get_shader_info_log(shader)
                        );
                    }
                    gl.attach_shader(program, shader);
                    shaders.push(shader);
                }
                gl.link_program(program);
                let linked = gl.get_program_link_status(program);
                for shader in shaders {
                    gl.detach_shader(program, shader);
                    gl.delete_shader(shader);
                }
                if !linked {
                    log::warn!(
                        "the drag image's program did not link: {}",
                        gl.get_program_info_log(program)
                    );
                    gl.delete_program(program);
                    return None;
                }
                let Ok(vertices) = gl.create_vertex_array() else {
                    gl.delete_program(program);
                    return None;
                };
                Some(DragProgram {
                    program,
                    vertices,
                    rect: gl.get_uniform_location(program, "u_rect"),
                })
            }
        }
    }

    /// The drag image as a texture, and the serial of the pixels in it.
    struct DragLayer {
        layer: Layer,
        serial: u64,
    }

    /// One view's pixels on the GPU.
    pub(crate) struct AccelFrame {
        target: Rc<GlTarget>,
        view: Option<Layer>,
        popup: Option<Layer>,
        drag: Option<DragLayer>,
        /// Chromium's surfaces bound to textures, the one used last at
        /// the end: the view's and the popup widget's apart, since each
        /// drops the bindings of another size.
        lent: [Vec<Lent>; 2],
        /// Made at the first drag; `Some(None)` once making it failed.
        program: Option<Option<DragProgram>>,
    }

    impl AccelFrame {
        pub(crate) fn new(target: Rc<GlTarget>) -> AccelFrame {
            AccelFrame {
                target,
                view: None,
                popup: None,
                drag: None,
                lent: [Vec::new(), Vec::new()],
                program: None,
            }
        }

        /// The context of the window this view is in, for a view made
        /// beside it.
        pub(crate) fn target(&self) -> Rc<GlTarget> {
            self.target.clone()
        }

        /// Chromium painted the view, or (`popup`) its popup widget,
        /// into `surface`, an `IOSurfaceRef` lent for this call. False
        /// when the pixels could not be taken.
        pub(crate) fn paint(&mut self, popup: bool, surface: *mut c_void) -> bool {
            if surface.is_null() {
                return false;
            }
            let target = self.target.clone();
            let (layer, lent) = if popup {
                (&mut self.popup, &mut self.lent[1])
            } else {
                (&mut self.view, &mut self.lent[0])
            };
            target.with(|gl| copy_surface(gl, target.cgl, surface, layer, lent))
        }

        /// The popup widget closed: its pixels go.
        pub(crate) fn hide_popup(&mut self) {
            let lent = std::mem::take(&mut self.lent[1]);
            let popup = self.popup.take();
            if popup.is_some() || !lent.is_empty() {
                self.target.with(|gl| {
                    popup.into_iter().for_each(|layer| layer.delete(gl));
                    lent.into_iter().for_each(|bound| bound.delete(gl));
                });
            }
        }

        /// Let go of every pixel. True if there were any.
        pub(crate) fn release(&mut self) -> bool {
            let layers: Vec<Layer> = [
                self.view.take(),
                self.popup.take(),
                self.drag.take().map(|d| d.layer),
            ]
            .into_iter()
            .flatten()
            .collect();
            let lent: Vec<Lent> = self.lent.iter_mut().flat_map(std::mem::take).collect();
            if layers.is_empty() && lent.is_empty() {
                return false;
            }
            let held = !layers.is_empty();
            self.target.with(|gl| {
                layers.into_iter().for_each(|layer| layer.delete(gl));
                lent.into_iter().for_each(|bound| bound.delete(gl));
            });
            held
        }

        /// The drag image as a texture, uploaded again when its pixels
        /// changed, with the program that draws it.
        fn drag_draw(&mut self, drag: Option<DragImage<'_>>) -> Option<DragDraw> {
            let Some(image) = drag else {
                if let Some(old) = self.drag.take() {
                    self.target.with(|gl| old.layer.delete(gl));
                }
                return None;
            };
            let target = self.target.clone();
            if self.drag.as_ref().is_none_or(|d| d.serial != image.serial) {
                let expected = image.width as usize * image.height as usize * 4;
                if image.bgra.len() != expected || expected == 0 {
                    return None;
                }
                let old = self.drag.take();
                self.drag = target.with(|gl| {
                    if let Some(old) = old {
                        old.layer.delete(gl);
                    }
                    Layer::make(
                        gl,
                        image.width as i32,
                        image.height as i32,
                        Some(image.bgra),
                    )
                    .map(|layer| DragLayer {
                        layer,
                        serial: image.serial,
                    })
                });
            }
            let program = (*self
                .program
                .get_or_insert_with(|| target.with(DragProgram::make)))?;
            let layer = &self.drag.as_ref()?.layer;
            Some(DragDraw {
                program,
                texture: layer.texture,
                at: image.at,
                size: (image.width, image.height),
            })
        }

        /// What copies this view into the window: the page, the popup
        /// widget at `popup_at` (from the view's top left) while one is
        /// shown, and the drag image. `None` before the first paint.
        pub(crate) fn blit(
            &mut self,
            popup_at: Option<(i32, i32)>,
            drag: Option<DragImage<'_>>,
        ) -> Option<BlitFn> {
            let drag = self.drag_draw(drag);
            let view = self.view.as_ref()?;
            let page = (view.framebuffer, (view.width, view.height));
            let popup = popup_at.and_then(|at| {
                self.popup
                    .as_ref()
                    .map(|p| (p.framebuffer, at, (p.width, p.height)))
            });
            Some(Box::new(move |gl: &glow::Context, rect: BlitRect| {
                let top = rect.y_from_bottom + rect.height;
                // SAFETY: called from the shell's paint pass, with the
                // window's context current and its framebuffer bound for
                // drawing; egui's painter sets its own state again after
                // a callback.
                unsafe {
                    let copy = |from: glow::Framebuffer, at: (i32, i32), size: (i32, i32)| {
                        let (left, top, right, bottom) = placed(rect.x, top, at, size);
                        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
                        gl.blit_framebuffer(
                            0,
                            0,
                            size.0,
                            size.1,
                            left,
                            top,
                            right,
                            bottom,
                            glow::COLOR_BUFFER_BIT,
                            glow::NEAREST,
                        );
                    };
                    copy(page.0, (0, 0), page.1);
                    if let Some((from, at, size)) = popup {
                        copy(from, at, size);
                    }
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                    if let Some(drag) = drag {
                        let [x0, y0, x1, y1] =
                            in_viewport(drag.at, drag.size, (rect.width, rect.height));
                        gl.use_program(Some(drag.program.program));
                        gl.bind_vertex_array(Some(drag.program.vertices));
                        gl.active_texture(glow::TEXTURE0);
                        gl.bind_texture(glow::TEXTURE_2D, Some(drag.texture));
                        gl.uniform_4_f32(drag.program.rect.as_ref(), x0, y0, x1, y1);
                        gl.enable(glow::BLEND);
                        gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                        gl.bind_vertex_array(None);
                        gl.use_program(None);
                    }
                }
            }))
        }
    }

    impl Drop for AccelFrame {
        fn drop(&mut self) {
            self.release();
            if let Some(Some(program)) = self.program.take() {
                // SAFETY: `with` makes the context current, and the names
                // are this view's own.
                self.target.with(|gl| unsafe {
                    gl.delete_vertex_array(program.vertices);
                    gl.delete_program(program.program);
                });
            }
        }
    }

    /// The drag image, ready to draw.
    #[derive(Clone, Copy)]
    struct DragDraw {
        program: DragProgram,
        texture: glow::Texture,
        at: (i32, i32),
        size: (u32, u32),
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    use std::rc::Rc;
    use std::sync::Arc;

    use osmena_engine::BlitFn;
    use osmena_engine::glow;

    use super::DragImage;

    /// No window's context takes Chromium's shared textures here.
    pub(crate) enum GlTarget {}

    impl GlTarget {
        pub(crate) fn current(_gl: Arc<glow::Context>) -> Option<Rc<GlTarget>> {
            None
        }
    }

    /// Never made: there is no `GlTarget` to make it for.
    pub(crate) struct AccelFrame {
        target: Rc<GlTarget>,
    }

    impl AccelFrame {
        pub(crate) fn new(target: Rc<GlTarget>) -> AccelFrame {
            AccelFrame { target }
        }

        pub(crate) fn target(&self) -> Rc<GlTarget> {
            self.target.clone()
        }

        pub(crate) fn hide_popup(&mut self) {}

        pub(crate) fn release(&mut self) -> bool {
            false
        }

        pub(crate) fn blit(
            &mut self,
            _popup_at: Option<(i32, i32)>,
            _drag: Option<DragImage<'_>>,
        ) -> Option<BlitFn> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{in_viewport, placed};

    #[test]
    fn a_view_lands_at_its_own_size_from_the_targets_top_left() {
        // A target whose top is 700 pixels above the window's bottom and
        // 10 from its left: a 300 by 200 view fills from there down.
        assert_eq!(placed(10, 700, (0, 0), (300, 200)), (10, 700, 310, 500));
    }

    #[test]
    fn a_popup_lands_where_chromium_placed_it_in_the_view() {
        // 40 right of and 60 under the view's top left.
        assert_eq!(placed(10, 700, (40, 60), (100, 50)), (50, 640, 150, 590));
    }

    #[test]
    fn a_drag_image_is_placed_in_the_viewport_from_its_top_left() {
        // The whole viewport.
        assert_eq!(
            in_viewport((0, 0), (200, 100), (200, 100)),
            [-1.0, 1.0, 1.0, -1.0]
        );
        // Its lower right quarter.
        assert_eq!(
            in_viewport((100, 50), (100, 50), (200, 100)),
            [0.0, 0.0, 1.0, -1.0]
        );
        // Partly off the left edge: the viewport clips it.
        assert_eq!(in_viewport((-100, 0), (200, 100), (200, 100))[0], -2.0);
    }
}
