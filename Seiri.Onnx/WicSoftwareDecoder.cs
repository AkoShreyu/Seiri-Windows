using System.Runtime.InteropServices;
using Seiri.Core;
using Seiri.Core.Models;

namespace Seiri.Onnx;

/// <summary>
/// CPU WIC decode (CopyPixels, no D2D). Used when GDI+ rejects a file —
/// the library has many WebP payloads with a .jpg extension.
/// </summary>
internal static class WicSoftwareDecoder
{
    private const uint GenericRead = 0x80000000;
    private const uint ClsctxInprocServer = 1;
    private const uint DecodeMetadataCacheOnDemand = 0;
    private const uint DitherNone = 0;
    private const uint PaletteCustom = 0;
    private const uint InterpolationFant = 3;

    private static readonly Guid ClsidFactory = new("CACAF262-9370-4615-A13B-9F5539DA4C0A");
    private static readonly Guid IidFactory = new("EC5EC8A9-C395-4314-9C77-54D7A935FF70");
    private static readonly Guid Format32bppBgra = new("6FDDC324-4E03-4BFE-B185-3D77768DC910");

    public static TaggerImage Load(string path, int maxEdge)
    {
        var orientation = ExifOrientation.TryReadPath(path);
        var hr = CoCreateInstance(in ClsidFactory, IntPtr.Zero, ClsctxInprocServer, in IidFactory, out var unk);
        if (hr < 0)
        {
            Marshal.ThrowExceptionForHR(hr);
        }

        var factory = (IWICImagingFactory)unk;
        IWICBitmapDecoder? decoder = null;
        IWICBitmapFrameDecode? frame = null;
        IWICBitmapScaler? scaler = null;
        IWICFormatConverter? converter = null;
        try
        {
            decoder = factory.CreateDecoderFromFilename(path, IntPtr.Zero, GenericRead, DecodeMetadataCacheOnDemand);
            frame = decoder.GetFrame(0);
            frame.GetSize(out var width, out var height);
            if (width == 0 || height == 0)
            {
                throw new InvalidDataException($"Could not decode '{path}'.");
            }

            IWICBitmapSource source = (IWICBitmapSource)frame;
            if (maxEdge > 0 && Math.Max(width, height) > (uint)maxEdge)
            {
                var factor = maxEdge / (double)Math.Max(width, height);
                var nw = Math.Max(1u, (uint)Math.Round(width * factor));
                var nh = Math.Max(1u, (uint)Math.Round(height * factor));
                scaler = factory.CreateBitmapScaler();
                scaler.Initialize(source, nw, nh, InterpolationFant);
                source = (IWICBitmapSource)scaler;
                width = nw;
                height = nh;
            }

            converter = factory.CreateFormatConverter();
            var format = Format32bppBgra;
            converter.Initialize(source, ref format, DitherNone, IntPtr.Zero, 0, PaletteCustom);

            var stride = width * 4;
            var bgra = new byte[stride * height];
            var pin = GCHandle.Alloc(bgra, GCHandleType.Pinned);
            try
            {
                converter.CopyPixels(IntPtr.Zero, stride, (uint)bgra.Length, pin.AddrOfPinnedObject());
            }
            finally
            {
                pin.Free();
            }

            var oriented = ExifOrientation.ApplyBgra(bgra, (int)width, (int)height, orientation);
            return new TaggerImage { Bgra = oriented.Bgra, Width = oriented.Width, Height = oriented.Height };
        }
        finally
        {
            Release(converter);
            Release(scaler);
            Release(frame);
            Release(decoder);
            Release(factory);
        }
    }

    private static void Release(object? com)
    {
        if (com is not null && Marshal.IsComObject(com))
        {
            Marshal.ReleaseComObject(com);
        }
    }

    [DllImport("ole32.dll")]
    private static extern int CoCreateInstance(
        in Guid rclsid,
        IntPtr pUnkOuter,
        uint dwClsContext,
        in Guid riid,
        [MarshalAs(UnmanagedType.IUnknown)] out object ppv);

    [ComImport]
    [Guid("EC5EC8A9-C395-4314-9C77-54D7A935FF70")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IWICImagingFactory
    {
        IWICBitmapDecoder CreateDecoderFromFilename(
            [MarshalAs(UnmanagedType.LPWStr)] string wzFilename,
            IntPtr pguidVendor,
            uint dwDesiredAccess,
            uint metadataOptions);

        IWICBitmapDecoder CreateDecoderFromStream(IntPtr pIStream, IntPtr pguidVendor, uint metadataOptions);

        IWICBitmapDecoder CreateDecoderFromFileHandle(UIntPtr hFile, IntPtr pguidVendor, uint metadataOptions);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object CreateComponentInfo(in Guid clsidComponent);

        IWICBitmapDecoder CreateDecoder(in Guid guidContainerFormat, IntPtr pguidVendor);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object CreateEncoder(in Guid guidContainerFormat, IntPtr pguidVendor);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object CreatePalette();

        IWICFormatConverter CreateFormatConverter();

        IWICBitmapScaler CreateBitmapScaler();
    }

    [ComImport]
    [Guid("9EDDE9E7-8DEE-47EA-99DF-E6FAF2ED44BF")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IWICBitmapDecoder
    {
        void QueryCapability(IntPtr pIStream, out uint pdwCapability);

        void Initialize(IntPtr pIStream, uint cacheOptions);

        void GetContainerFormat(out Guid pguidContainerFormat);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetDecoderInfo();

        void CopyPalette(IntPtr pIPalette);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetMetadataQueryReader();

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetPreview();

        void GetColorContexts(uint cCount, IntPtr ppIColorContexts, out uint pcActualCount);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetThumbnail();

        void GetFrameCount(out uint pCount);

        IWICBitmapFrameDecode GetFrame(uint index);
    }

    [ComImport]
    [Guid("00000120-A8F2-4877-BA0A-FD2B6645FB94")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IWICBitmapSource
    {
        void GetSize(out uint puiWidth, out uint puiHeight);

        void GetPixelFormat(out Guid pPixelFormat);

        void GetResolution(out double pDpiX, out double pDpiY);

        void CopyPalette(IntPtr pIPalette);

        void CopyPixels(IntPtr prc, uint cbStride, uint cbBufferSize, IntPtr pbBuffer);
    }

    [ComImport]
    [Guid("3B16811B-6A43-4EC9-A813-3D930C13B940")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IWICBitmapFrameDecode
    {
        void GetSize(out uint puiWidth, out uint puiHeight);

        void GetPixelFormat(out Guid pPixelFormat);

        void GetResolution(out double pDpiX, out double pDpiY);

        void CopyPalette(IntPtr pIPalette);

        void CopyPixels(IntPtr prc, uint cbStride, uint cbBufferSize, IntPtr pbBuffer);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetMetadataQueryReader();

        void GetColorContexts(uint cCount, IntPtr ppIColorContexts, out uint pcActualCount);

        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetThumbnail();
    }

    [ComImport]
    [Guid("00000301-A8F2-4877-BA0A-FD2B6645FB94")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IWICFormatConverter
    {
        void GetSize(out uint puiWidth, out uint puiHeight);

        void GetPixelFormat(out Guid pPixelFormat);

        void GetResolution(out double pDpiX, out double pDpiY);

        void CopyPalette(IntPtr pIPalette);

        void CopyPixels(IntPtr prc, uint cbStride, uint cbBufferSize, IntPtr pbBuffer);

        void Initialize(
            IWICBitmapSource pISource,
            ref Guid dstFormat,
            uint dither,
            IntPtr pIPalette,
            double alphaThresholdPercent,
            uint paletteTranslate);
    }

    [ComImport]
    [Guid("00000302-A8F2-4877-BA0A-FD2B6645FB94")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IWICBitmapScaler
    {
        void GetSize(out uint puiWidth, out uint puiHeight);

        void GetPixelFormat(out Guid pPixelFormat);

        void GetResolution(out double pDpiX, out double pDpiY);

        void CopyPalette(IntPtr pIPalette);

        void CopyPixels(IntPtr prc, uint cbStride, uint cbBufferSize, IntPtr pbBuffer);

        void Initialize(IWICBitmapSource pISource, uint uiWidth, uint uiHeight, uint mode);
    }
}
