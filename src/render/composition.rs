use std::sync::Mutex;

use windows::Foundation::{IPropertyValue, IPropertyValueStatics, Size};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionEffectBrush, CompositionEffectSourceParameter, CompositionRoundedRectangleGeometry,
    Compositor, ContainerVisual, SpriteVisual, Visual,
};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER, HMODULE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIDevice3};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::core::{
    BOOL, Error, GUID, HSTRING, IInspectable, Interface, PCWSTR, Result, implement,
};
use windows_numerics::{Vector2, Vector3};

use crate::config::DockMode;
use crate::monitor::MetricsSnapshot;
use crate::state::{ThemeMode, View};

use super::d2d::{Foreground, Scene};
use super::{COMPACT_HEIGHT, COMPACT_WIDTH, Frame, Highlight, Rect};

pub struct Composition {
    hwnd: HWND,
    target: DesktopWindowTarget,
    root: ContainerVisual,
    backdrop: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    transparency_enabled: bool,
    foreground: SpriteVisual,
    surface: ICompositionDrawingSurfaceInterop,
    device: ID2D1Device,
    dxgi: IDXGIDevice,
    window_size: SIZE,
    surface_size: SIZE,
    side_view: Option<View>,
    painter: Foreground,
    backdrop_bounds: Option<(Rect, f32)>,
    opacity: f32,
    _compositor: Compositor,
}

impl Composition {
    pub fn has_backdrop(&self) -> bool {
        self.transparency_enabled && self.backdrop.is_some()
    }

    pub fn new(hwnd: HWND, width: i32, height: i32, transparency_enabled: bool) -> Result<Self> {
        let host_backdrop = enable_host_backdrop(hwnd);
        let compositor = Compositor::new()?;
        let root = compositor.CreateContainerVisual()?;
        let children = root.Children()?;
        let foreground = compositor.CreateSpriteVisual()?;
        let interop: ICompositorInterop = compositor.cast()?;
        let factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory1>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let device = create_d3d_device()?;
        let dxgi: IDXGIDevice = device.cast()?;
        let device = unsafe { factory.CreateDevice(&dxgi)? };
        let graphics = unsafe { interop.CreateGraphicsDevice(&device)? };
        // Allocate the backing store at the first draw, when the dock and DPI are known.
        let surface = graphics.CreateDrawingSurface(
            Size {
                Width: 1.0,
                Height: 1.0,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        foreground.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        children.InsertAtTop(&foreground)?;
        let painter = Foreground::new()?;
        let surface = surface.cast()?;
        let desktop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop.CreateDesktopWindowTarget(hwnd, true)? };
        let mut composition = Self {
            hwnd,
            _compositor: compositor,
            target,
            root,
            backdrop: None,
            transparency_enabled,
            foreground,
            surface,
            device,
            dxgi,
            window_size: SIZE {
                cx: width,
                cy: height,
            },
            surface_size: SIZE { cx: 1, cy: 1 },
            side_view: None,
            painter,
            backdrop_bounds: None,
            opacity: 1.0,
        };
        composition.target.SetRoot(&composition.root)?;
        if transparency_enabled {
            composition.attach_backdrop(host_backdrop);
        }
        Ok(composition)
    }

    fn attach_backdrop(&mut self, host_backdrop: Result<()>) {
        if let Err(error) = host_backdrop {
            report_backdrop_failure("DwmSetWindowAttribute(DWMWA_USE_HOSTBACKDROPBRUSH)", &error);
            return;
        }
        let backdrop = (|| {
            let (visual, geometry) = create_backdrop(&self._compositor)?;
            self.root.Children()?.InsertAtBottom(&visual)?;
            Ok((visual, geometry))
        })();
        match backdrop {
            Ok(backdrop) => {
                self.backdrop = Some(backdrop);
                self.backdrop_bounds = None;
            }
            Err(error) => {
                report_backdrop_failure("creating or attaching HostBackdropBrush", &error)
            }
        }
    }

    pub fn set_transparency_enabled(&mut self, enabled: bool) -> Result<()> {
        if self.transparency_enabled == enabled {
            return Ok(());
        }
        if let Some((visual, _)) = &self.backdrop {
            visual.SetIsVisible(enabled)?;
        } else if enabled {
            self.attach_backdrop(enable_host_backdrop(self.hwnd));
        }
        self.transparency_enabled = enabled;
        Ok(())
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        self.window_size = SIZE {
            cx: width,
            cy: height,
        };
    }

    fn fit_surface(&mut self, frame: Frame, scale: f32) -> Result<bool> {
        // Keep the HWND fixed. Only switch surface sizes at compact/animation boundaries.
        let mut size = self.window_size;
        if frame.dock == DockMode::Top
            && frame.shape.h == COMPACT_HEIGHT
            && frame.shape.w == COMPACT_WIDTH
        {
            // Match the outermost shadow band and reserve an antialiasing pixel.
            size.cy = size.cy.min(
                ((frame.shape.y + frame.shape.h + super::d2d::SHADOW_BOTTOM) * scale).ceil() as i32
                    + 1,
            );
        }
        if self.surface_size == size {
            return Ok(false);
        }
        let shrunk = size.cy < self.surface_size.cy || size.cx < self.surface_size.cx;
        unsafe { self.surface.Resize(size)? };
        self.foreground.SetSize(Vector2 {
            X: size.cx as f32,
            Y: size.cy as f32,
        })?;
        self.surface_size = size;
        Ok(shrunk)
    }

    pub fn draw(
        &mut self,
        frame: Frame,
        metrics: &MetricsSnapshot,
        theme: ThemeMode,
        scale: f32,
        hover: Option<Highlight>,
    ) -> Result<()> {
        if frame.opacity != self.opacity {
            self.root.SetOpacity(frame.opacity)?;
            self.opacity = frame.opacity;
        }
        if self.backdrop_bounds != Some((frame.shape, scale)) {
            if let Some((visual, geometry)) = &self.backdrop {
                let shape = frame.shape;
                let size = Vector2 {
                    X: shape.w * scale,
                    Y: shape.h * scale,
                };
                let radius = shape.radius * scale;
                visual.SetOffset(Vector3 {
                    X: shape.x * scale,
                    Y: shape.y * scale,
                    Z: 0.0,
                })?;
                visual.SetSize(size)?;
                geometry.SetSize(size)?;
                geometry.SetCornerRadius(Vector2 {
                    X: radius,
                    Y: radius,
                })?;
            }
            self.backdrop_bounds = Some((frame.shape, scale));
        }
        let shrunk = self.fit_surface(frame, scale)?;
        let mut offset = POINT::default();
        let context: ID2D1DeviceContext = unsafe { self.surface.BeginDraw(None, &mut offset)? };
        let result = self.painter.draw(
            &context,
            Vector2 {
                X: offset.x as f32,
                Y: offset.y as f32,
            },
            &Scene {
                frame,
                metrics,
                theme,
                scale,
                hover,
                blurred: self.has_backdrop(),
            },
        );
        drop(context);
        let completed = unsafe { self.surface.EndDraw() };
        result.and(completed)?;
        let collapsed = side_collapsed(&mut self.side_view, frame);
        if shrunk || collapsed {
            self.trim();
        }
        Ok(())
    }

    // Only discard unused glyph textures and transient targets between draws.
    pub(super) fn trim(&self) {
        unsafe { self.device.ClearResources(0) };
        if let Ok(device) = self.dxgi.cast::<IDXGIDevice3>() {
            unsafe { device.Trim() };
        }
    }
}

// The side views share one surface. Remember even a partially drawn expansion,
// but wait for the closing springs to settle before releasing its resources.
fn side_collapsed(previous: &mut Option<View>, frame: Frame) -> bool {
    if frame.dock == DockMode::Top {
        *previous = None;
        return false;
    }
    if !frame.settled && frame.view != View::Expanded {
        return false;
    }
    matches!(
        (previous.replace(frame.view), frame.view),
        (Some(View::Expanded), View::Compact | View::Bubble) | (Some(View::Compact), View::Bubble)
    )
}

impl Drop for Composition {
    fn drop(&mut self) {
        let _ = self.target.SetRoot(None::<&Visual>);
        let _ = self.target.Close();
        let _ = self._compositor.Close();
    }
}

fn create_d3d_device() -> Result<ID3D11Device> {
    let create = |driver, flags| {
        let mut device = None;
        unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        device.ok_or_else(|| Error::from_hresult(E_POINTER))
    };
    // On this small surface WARP's parallel command processing costs more than the draw.
    // Keep the device thread-safe for Composition and retain the hardware fallback.
    create(
        D3D_DRIVER_TYPE_WARP,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT
            | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    )
    .or_else(|_| create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
}

fn enable_host_backdrop(hwnd: HWND) -> Result<()> {
    let enabled = BOOL(1);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&enabled as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        )
    }
}

fn report_backdrop_failure(api: &str, error: &Error) {
    let message = HSTRING::from(format!(
        "XiLan: {api} failed (HRESULT 0x{:08X}). Using the frosted tint.\n",
        error.code().0 as u32,
    ));
    unsafe { OutputDebugStringW(&message) };
}

fn create_backdrop(
    compositor: &Compositor,
) -> Result<(SpriteVisual, CompositionRoundedRectangleGeometry)> {
    let backdrop = compositor.CreateHostBackdropBrush()?;
    let source: IGraphicsEffectSource =
        CompositionEffectSourceParameter::Create(&HSTRING::from("Backdrop"))?.cast()?;
    let properties: IPropertyValueStatics =
        unsafe { RoGetActivationFactory(&HSTRING::from("Windows.Foundation.PropertyValue"))? };
    let blur: IGraphicsEffect = NativeEffect::new(
        CLSID_D2D1GaussianBlur,
        source,
        vec![
            box_property(&properties, Property::Single(22.0))?,
            box_property(&properties, Property::UInt32(1))?,
            box_property(&properties, Property::UInt32(1))?,
        ],
    )
    .into();
    let saturation: IGraphicsEffect = NativeEffect::new(
        CLSID_D2D1Saturation,
        blur.cast()?,
        vec![box_property(&properties, Property::Single(1.18))?],
    )
    .into();
    let brush: CompositionEffectBrush =
        compositor.CreateEffectFactory(&saturation)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("Backdrop"), &backdrop)?;
    let visual = compositor.CreateSpriteVisual()?;
    let geometry = compositor.CreateRoundedRectangleGeometry()?;
    let clip = compositor.CreateGeometricClipWithGeometry(&geometry)?;
    visual.SetClip(&clip)?;
    visual.SetBrush(&brush)?;
    Ok((visual, geometry))
}

// Take a factory reference from this apartment. Composition can be recreated
// after the previous apartment has released its WinRT servers.
enum Property {
    Single(f32),
    UInt32(u32),
}

fn box_property(factory: &IPropertyValueStatics, property: Property) -> Result<IPropertyValue> {
    let mut object = std::ptr::null_mut();
    let vtable = factory.vtable();
    unsafe {
        match property {
            Property::Single(value) => (vtable.CreateSingle)(factory.as_raw(), value, &mut object),
            Property::UInt32(value) => (vtable.CreateUInt32)(factory.as_raw(), value, &mut object),
        }
        .ok()?;
        let inspectable: IInspectable = windows_core::Type::from_abi(object)?;
        inspectable.cast()
    }
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct NativeEffect {
    id: GUID,
    source: IGraphicsEffectSource,
    properties: Vec<IPropertyValue>,
    name: Mutex<HSTRING>,
}

impl NativeEffect {
    fn new(id: GUID, source: IGraphicsEffectSource, properties: Vec<IPropertyValue>) -> Self {
        Self {
            id,
            source,
            properties,
            name: Mutex::default(),
        }
    }
}

impl IGraphicsEffectSource_Impl for NativeEffect_Impl {}

impl IGraphicsEffect_Impl for NativeEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self
            .name
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone())
    }

    fn SetName(&self, value: &HSTRING) -> Result<()> {
        *self.name.lock().unwrap_or_else(|error| error.into_inner()) = value.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for NativeEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if index.is_null() || mapping.is_null() {
            return Err(Error::from_hresult(E_POINTER));
        }
        let name = unsafe { name.to_string() }.map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        let property = match name.as_str() {
            "StandardDeviation" | "Saturation" => 0,
            "Optimization" if self.id == CLSID_D2D1GaussianBlur => 1,
            "BorderMode" if self.id == CLSID_D2D1GaussianBlur => 2,
            _ => return Err(Error::from_hresult(E_INVALIDARG)),
        };
        unsafe {
            *index = property;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        self.properties
            .get(index as usize)
            .cloned()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(Error::from_hresult(E_INVALIDARG))
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Motion;
    use crate::state::IslandState;

    #[test]
    fn side_resources_are_released_once_after_the_last_spring_settles() {
        for dock in [DockMode::Left, DockMode::Right] {
            let mut state = IslandState::new(dock);
            let mut motion = Motion::new(dock);
            let mut previous = None;
            for (view, release) in [
                (View::Compact, false),
                (View::Expanded, false),
                (View::Compact, true),
                (View::Bubble, true),
                (View::Compact, false),
                (View::Expanded, false),
                (View::Bubble, true),
            ] {
                state.view = view;
                motion.target(&state);
                for _ in 0..144 {
                    if !motion.animating() {
                        break;
                    }
                    assert!(!side_collapsed(&mut previous, motion.frame(&state)));
                    motion.step(1.0 / 144.0);
                }
                let frame = motion.frame(&state);
                assert!(frame.settled);
                assert_eq!(side_collapsed(&mut previous, frame), release);
                assert!(!side_collapsed(&mut previous, frame));
            }
        }
    }

    #[test]
    fn interrupted_side_transitions_wait_for_a_visible_collapse() {
        let mut state = IslandState::new(DockMode::Right);
        let mut motion = Motion::new(state.dock);
        let mut previous = None;
        for _ in 0..6 {
            state.click_side();
            motion.target(&state);
            motion.step(0.12);
            assert!(!side_collapsed(&mut previous, motion.frame(&state)));
        }
        state.suppress(true);
        motion.target(&state);
        motion.step(0.08);
        assert!(!side_collapsed(&mut previous, motion.frame(&state)));
        state.suppress(false);
        motion.target(&state);
        motion.step(1.0);
        assert!(side_collapsed(&mut previous, motion.frame(&state)));

        state.click_side();
        motion.target(&state);
        motion.step(1.0);
        assert!(!side_collapsed(&mut previous, motion.frame(&state)));
        for dock in [DockMode::Top, DockMode::Left] {
            state.dock_at(dock);
            let frame = Motion::new(dock).frame(&state);
            assert!(!side_collapsed(&mut previous, frame));
        }
    }
}
