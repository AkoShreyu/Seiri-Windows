namespace Seiri.Core;

public static class SidecarPresence
{
    /// <summary>
    /// True only when the image is readable and the sidecar is confirmed absent.
    /// Access errors and a missing image leave the index alone.
    /// </summary>
    public static bool ImagePresentAndSidecarGone(string imagePath, string sidecarPath)
    {
        if (string.IsNullOrEmpty(imagePath) || string.IsNullOrEmpty(sidecarPath))
        {
            return false;
        }

        try
        {
            if (!File.Exists(imagePath))
            {
                return false;
            }
        }
        catch
        {
            return false;
        }

        try
        {
            using var stream = new FileStream(
                sidecarPath,
                FileMode.Open,
                FileAccess.Read,
                FileShare.ReadWrite | FileShare.Delete);
            return false;
        }
        catch (FileNotFoundException)
        {
            return true;
        }
        catch
        {
            return false;
        }
    }
}
