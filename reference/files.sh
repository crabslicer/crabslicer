# SPDX-License-Identifier: AGPL-3.0-only
# The files of src/libslic3r that are built into the reference, for build.sh and fits.sh.

# As they are.
PLAIN=(libslic3r ShortEdgeCollapse TriangleSetSampling NormalUtils Point MultiPoint Polygon Line Polyline ExPolygon BoundingBox ClipperUtils ClipperZUtils Surface \
    SurfaceCollection Flow ExtrusionEntity ExtrusionEntityCollection PrintConfig Config MaterialType Circle \
    BridgeDetector VariableWidth PrincipalComponents2D Geometry Geometry/ConvexHull Layer \
    PrintRegion MutablePolygon Fill/FillCrossHatch EdgeGrid GCodeWriter Extruder Slicing PlaceholderParser \
    GCode/AdaptivePAProcessor GCode/AdaptivePAInterpolator GCode/PchipInterpolatorHelper GCode/GCodeProcessor GCode/ToolOrdering GCodeReader GCode/SeamContour GCode/PreciseSeam LocalesUtils \
    MultiNozzleUtils IMEXHelpers GCode/WipePathHelpers GCode/MachineKinematics GCode/OrderingStrategies Fill/FillCornerSmoothing \
    BeltTransform Support/BeltFloorContext GCode/MachineFrameTransform GCode/ElegooGCodeProcessorHelper InstanceLock PresetCacheFormat FilamentMixer Fill/AdaptiveInfillField GCode/ExclusionVolumePathCheck \
    Preset PresetBundle AppConfig Geometry/Voronoi Geometry/VoronoiUtils Arachne/SkeletalTrapezoidationGraph Arachne/WallToolPaths \
    Arachne/BeadingStrategy/{BeadingStrategy,BeadingStrategyFactory,DistributedBeadingStrategy,LimitedBeadingStrategy} \
    Arachne/BeadingStrategy/{OuterWallInset,Redistribute,Widening}BeadingStrategy Arachne/utils/{ExtrusionLine,PolylineStitcher,SquareGrid} \
    MinimumSpanningTree TriangleSelector)

# With the changes that build.sh makes, which PerimeterGenerator.cpp gets too, and single functions of others.
CHANGED=(TriangleMesh TriangleMeshSlicer PrintObject LayerRegion Algorithm/RegionExpansion Fill/Fill Fill/FillBase \
    Fill/FillRectilinear Fill/FillConcentric ShortestPath Brim GCode GCode/CoolingBuffer GCode/SeamPlacer Arachne/SkeletalTrapezoidation \
    Support/SupportMaterial Support/SupportCommon Support/TreeSupport Support/TreeModelVolumes)
