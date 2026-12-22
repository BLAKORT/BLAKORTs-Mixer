using System.Diagnostics;
using System.Windows;

namespace AudioMixer;

// What the Mic, app and File strips have in common.
public interface IStrip : IDisposable
{
    string Title { get; }
    bool Hidden { get; set; } // Default layout only; a hidden strip keeps working
}

// One piece of an own layout: which control of which strip, and where it is.
public sealed class Piece
{
    public string Strip { get; set; } = "";
    public string Kind { get; set; } = "";
    public double X { get; set; }
    public double Y { get; set; }
    public double W { get; set; }
    public double H { get; set; }

    internal Rect Box { get => new(X, Y, W, H); set { X = value.X; Y = value.Y; W = value.Width; H = value.Height; } }
}

// A layout the user made. Saved in ui.json.
public sealed class CustomLayout
{
    public string Name { get; set; } = "";
    public double Width { get; set; }  // the window's size
    public double Height { get; set; }
    public int? Left { get; set; }     // its corner, in screen pixels
    public int? Top { get; set; }
    public List<Piece> Pieces { get; set; } = [];

    public const string Card = "card", Title = "name"; // these two move the whole strip
    const double Grid = 4, Gap = 4, CellW = 88, CellH = 196;

    static double Snap(double v) => Math.Round(v / Grid) * Grid;

    // Name, fader and Mute of every strip, three strips in a row: fits a narrow window.
    public static CustomLayout Starter(string name, IEnumerable<string> strips)
    {
        var layout = new CustomLayout { Name = name };
        var i = 0;
        foreach (var strip in strips)
        {
            layout.Pieces.AddRange(Cell(strip, Gap + i % 3 * (CellW + Gap), Gap + i / 3 * (CellH + Gap)));
            i++;
        }
        layout.Width = 3 * (CellW + Gap) + Gap + 24; // plus the window frame, and the toolbar and title bar
        layout.Height = (i + 2) / 3 * (CellH + Gap) + Gap + 88;
        return layout;
    }

    public static List<Piece> Cell(string strip, double x, double y) =>
    [
        new() { Strip = strip, Kind = Card, Box = new(x, y, CellW, CellH) },
        new() { Strip = strip, Kind = Title, Box = new(x + 12, y + 4, CellW - 24, 20) },
        new() { Strip = strip, Kind = "fader", Box = new(x + 4, y + 28, CellW - 8, 132) },
        new() { Strip = strip, Kind = "mute", Box = new(x + 8, y + 164, CellW - 16, 28) },
    ];

    // A strip that was just added needs its app picker too.
    public static List<Piece> NewStrip(string strip)
    {
        var pieces = Cell(strip, 0, 0);
        pieces[0].H += 36;
        pieces[3].Y += 36;
        pieces.Add(new() { Strip = strip, Kind = "app", Box = new(4, 164, CellW - 8, 32) });
        return pieces;
    }

    // Moves boxes together, never past the left or top edge.
    public static Rect[] Move(Rect[] boxes, Vector by)
    {
        var x = Math.Max(Snap(by.X), -boxes.Min(b => b.X));
        var y = Math.Max(Snap(by.Y), -boxes.Min(b => b.Y));
        return [.. boxes.Select(b => new Rect(b.X + x, b.Y + y, b.Width, b.Height))];
    }

    // Resizes the first box by its lower right corner; the others scale along inside it.
    public static Rect[] Resize(Rect[] boxes, Vector by)
    {
        var from = boxes[0];
        var least = boxes.Length > 1 ? 40 : 16;
        var fx = Math.Max(least, Snap(from.Width + by.X)) / from.Width;
        var fy = Math.Max(least, Snap(from.Height + by.Y)) / from.Height;
        return [.. boxes.Select(b => new Rect(Snap(from.X + (b.X - from.X) * fx), Snap(from.Y + (b.Y - from.Y) * fy),
            Math.Max(8, Snap(b.Width * fx)), Math.Max(8, Snap(b.Height * fy))))];
    }

    // The first empty place for something this big, from the top left; below everything if the width is full.
    public Point FreeSpot(Size size, double width)
    {
        var bottom = Pieces.Count == 0 ? 0 : Pieces.Max(p => p.Y + p.H);
        for (var y = Gap; y < bottom; y += Grid)
            for (var x = Gap; x == Gap || x + size.Width + Gap <= width; x += Grid)
            {
                var spot = new Rect(x, y, size.Width, size.Height);
                if (!Pieces.Any(p => p.Box.IntersectsWith(spot))) return spot.TopLeft;
            }
        return new(Gap, Snap(bottom) + Gap);
    }

    public static void SelfCheck()
    {
        var one = new Rect(4, 8, 40, 40);
        Debug.Assert(Move([one], new(-100, 5)) is [{ X: 0, Y: 12 }], "Layout: a piece must stop at the edge");
        Debug.Assert(Resize([one], new(-100, 9)) is [{ Width: 16, Height: 48 }], "Layout: smallest piece");
        Debug.Assert(Resize([one, new(24, 28, 20, 20)], new(40, 40)) is [_, { X: 44, Y: 48, Width: 40, Height: 40 }], "Layout: pieces scale with their strip");
        var starter = Starter("x", ["a", "b", "c", "d"]);
        Debug.Assert(starter.FreeSpot(new(CellW, CellH), 288) == new Point(Gap + CellW + Gap, Gap + CellH + Gap), "Layout: free spot beside the last strip");
    }
}
